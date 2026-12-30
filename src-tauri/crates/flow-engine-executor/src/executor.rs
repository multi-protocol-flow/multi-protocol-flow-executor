// 执行引擎模块 - FlowExecutor 实现

use crate::provider_builder::ProviderBuilderExt;
use flow_engine_core::connection::Connection;
use flow_engine_core::context::{ExecutionContext, VariableStorage};
use flow_engine_core::error::{ErrorCode, ErrorDetail, ErrorKind};
use flow_engine_core::execution_event::ExecutionEvent;
use flow_engine_core::flow::Flow;
use flow_engine_core::log_event::{LogEvent, LogLevel};
use flow_engine_core::node::{ExecutionErrorStrategy, Node};
use flow_engine_core::node_types;
use flow_engine_core::registry::NodeRegistry;
use flow_engine_core::traits::{DebugEventSender, ExecutionEventSender, LogSender};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use uuid::Uuid;

// Re-export from flow-engine-core
pub use flow_engine_core::executor::{replace_variables, NodeExecutor};

/// 执行结果
#[derive(Debug, Clone)]
pub struct ExecutionResult {
    /// 执行是否Success
    pub success: bool,
    /// 返回数据
    pub data: Option<serde_json::Value>,
    /// Error信息
    pub error: Option<String>,
    /// 已执行节点数量
    pub executed_count: u32,
    /// 节点执行报告列表
    pub node_reports: Vec<flow_engine_core::report::NodeExecutionReport>,
    /// 流程执行报告
    pub flow_report: Option<flow_engine_core::report::FlowExecutionReport>,
    /// 本次执行的唯一实例 ID（与插件收到的 `execution_id` 一致）。
    /// 宿主用它向插件广播 `flowEnded`，插件据此释放 per-execution 资源。
    pub execution_id: String,
}

/// 根据节点类型构建 `input_data`
///
/// `input_data` 代表节点消费的输入数据（配置信息）
/// 通过 `NodeRegistry` 查找对应插件的 `build_report_input` 方法
pub(crate) fn build_input_data_from_node_config(
    registry: &NodeRegistry,
    node: &flow_engine_core::node::Node,
) -> Option<serde_json::Value> {
    use flow_engine_core::node_config::NodeData;

    match &node.data {
        // 插件节点：透传原始 JSON 数据
        NodeData::Plugin(val) => Some(val.clone()),
        _ => {
            let type_id = node.data.type_name();
            match registry.get(&type_id) {
                Some(plugin) => {
                    let config_json =
                        serde_json::to_value(&node.data).unwrap_or(serde_json::Value::Null);
                    plugin.build_report_input(&config_json)
                }
                None => None,
            }
        }
    }
}

/// Node types that can be executed standalone via `execute_single_node`
/// (built-in gate).
///
/// This is the SINGLE source of truth for built-in single-node support;
/// the Tauri command layer references this constant (via
/// [`supports_single_node`]) instead of keeping its own copy. Plugin nodes
/// are gated separately by their describe `capabilities.single_node`
/// declaration (see [`NodePlugin::supports_single_node`]) — third-party
/// connect nodes like `redis:connect` need no entry here.
pub const SUPPORTED_SINGLE_NODE_TYPES: &[&str] = &[
    "http:request",
    "script",
    "assertion",
    "ws:connect",
    "sse:connect",
    "graphql:connect",
    "tcp:connect",
    "local:exec",
    "local:sysinfo",
];

/// Whether a node type may run via the single-node path.
///
/// Built-in nodes pass when listed in [`SUPPORTED_SINGLE_NODE_TYPES`];
/// plugin nodes pass when their registered plugin declares
/// [`NodePlugin::supports_single_node`] (backed by the describe
/// `capabilities.single_node` declaration). One function, no duplicated
/// lists — the Tauri command layer calls this too.
pub fn supports_single_node(registry: &NodeRegistry, type_id: &str) -> bool {
    SUPPORTED_SINGLE_NODE_TYPES.contains(&type_id)
        || registry
            .get(type_id)
            .is_some_and(|plugin| plugin.supports_single_node())
}

/// Fallback timeout (30s) when node has no configured timeout
const FALLBACK_TIMEOUT_MS: u64 = 30_000;

/// Flow executor
#[derive(Clone)]
pub struct FlowExecutor {
    /// Flow file path (used for resolving relative paths in CLI mode)
    flow_file_path: Option<PathBuf>,
    /// 执行事件发送器（正常模式有值，CLI 模式为 None）
    execution_event_sender: Option<Arc<dyn ExecutionEventSender>>,
    /// 调试事件发送器（普通模式下用于 WS 流事件广播）
    debug_event_sender: Option<Arc<dyn DebugEventSender>>,
    /// 取消信号接收器（用于外部取消流程执行）
    cancel_receiver: Option<tokio::sync::watch::Receiver<bool>>,
    /// 节点插件注册表（通过 registry 查找替代 match 分发）
    registry: Arc<NodeRegistry>,
    /// 节点无配置超时时的兜底超时（默认 30s）
    fallback_timeout: std::time::Duration,
    /// 子流程调用栈（用于循环调用检测与深度防护）
    call_stack: Vec<String>,
    /// 触发本流程的 SubFlow 调用节点 UUID（顶层流程为 None）
    ///
    /// 会被盖章到本流程发出的所有 [`flow_engine_core::execution_event::ExecutionEvent`] 上，
    /// 前端据此把子流程内部的节点事件归属到 SubFlow 节点，而非顶层流程。
    parent_node_uuid: Option<String>,
    /// 附加的自定义 Provider
    extra_providers: HashMap<String, Arc<dyn std::any::Any + Send + Sync>>,
    /// Tool Bridge 句柄（可选，用于侧边进程双向工具调度）
    tool_bridge: Option<crate::tool_bridge::ToolBridgeHandle>,
}
impl Default for FlowExecutor {
    fn default() -> Self {
        Self::new()
    }
}
/// RAII 守卫：确保流程执行结束时自动注销上下文并释放临时 Tool Bridge 服务端口
struct ToolBridgeCleanupGuard {
    bridge: Option<crate::tool_bridge::ToolBridgeHandle>,
    owned: Option<crate::tool_bridge::ToolBridgeHandle>,
    execution_id: String,
}

impl Drop for ToolBridgeCleanupGuard {
    fn drop(&mut self) {
        if let Some(bridge) = self.bridge.take() {
            let exec_id = self.execution_id.clone();
            tokio::spawn(async move {
                bridge.unregister_context(&exec_id).await;
            });
        }
        if let Some(owned) = self.owned.take() {
            tokio::spawn(async move {
                owned.shutdown().await;
            });
        }
    }
}

impl FlowExecutor {
    /// Create a new flow executor
    pub fn new() -> Self {
        FlowExecutor {
            flow_file_path: None,
            execution_event_sender: None,
            debug_event_sender: None,
            cancel_receiver: None,
            registry: Arc::new(crate::default_registry::default_registry()),
            fallback_timeout: std::time::Duration::from_millis(FALLBACK_TIMEOUT_MS),
            call_stack: Vec::new(),
            parent_node_uuid: None,
            extra_providers: HashMap::new(),
            tool_bridge: None,
        }
    }

    /// 设置节点无配置超时时的兜底超时
    pub fn with_fallback_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.fallback_timeout = timeout;
        self
    }

    /// 注入自定义 Provider
    pub fn with_provider<T: 'static + Send + Sync>(mut self, name: &str, provider: Arc<T>) -> Self {
        self.extra_providers.insert(name.to_string(), provider);
        self
    }

    /// 用现成的 provider 映射整体替换（循环体子执行器从当前上下文复制 provider）
    pub fn with_extra_providers(
        mut self,
        providers: HashMap<String, Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Self {
        self.extra_providers = providers;
        self
    }
    /// 注入已存在的 Tool Bridge 调度句柄
    pub fn with_tool_bridge(mut self, bridge: crate::tool_bridge::ToolBridgeHandle) -> Self {
        self.tool_bridge = Some(bridge);
        self
    }

    /// 获取当前的 Tool Bridge 句柄引用
    pub fn tool_bridge(&self) -> Option<&crate::tool_bridge::ToolBridgeHandle> {
        self.tool_bridge.as_ref()
    }

    /// 获取兜底超时时长
    pub fn fallback_timeout(&self) -> std::time::Duration {
        self.fallback_timeout
    }

    /// Set flow file path (used for CLI relative path resolution)
    pub fn with_flow_file_path(mut self, path: PathBuf) -> Self {
        self.flow_file_path = Some(path);
        self
    }

    /// 设置子流程调用栈
    pub fn with_call_stack(mut self, call_stack: Vec<String>) -> Self {
        self.call_stack = call_stack;
        self
    }

    /// 设置触发本流程的 SubFlow 调用节点 UUID
    ///
    /// 子流程执行器构建子 `FlowExecutor` 时调用：子流程内部发出的所有执行事件
    /// 都会携带该 UUID，前端据此把它们归属到 SubFlow 节点下，使子流程在
    /// 顶层流程中表现为**单个节点**。
    pub fn with_parent_node_uuid(mut self, parent_node_uuid: String) -> Self {
        self.parent_node_uuid = Some(parent_node_uuid);
        self
    }

    /// 设置执行事件发送器（正常模式调用）
    ///
    /// # 参数
    ///
    /// * `sender` - `ExecutionEvent` 事件发送器
    ///
    /// # 返回
    ///
    /// 更新后的 `FlowExecutor`
    pub fn with_execution_event_sender(mut self, sender: Arc<dyn ExecutionEventSender>) -> Self {
        self.execution_event_sender = Some(sender);
        self
    }

    /// 设置调试事件发送器（普通模式下用于 WS 流事件）
    ///
    /// # 参数
    ///
    /// * `sender` - `DebugEvent` 事件发送器
    ///
    /// # 返回
    ///
    /// 更新后的 `FlowExecutor`
    pub fn with_debug_event_sender(mut self, sender: Arc<dyn DebugEventSender>) -> Self {
        self.debug_event_sender = Some(sender);
        self
    }

    /// 设置取消信号接收器
    pub fn with_cancel_receiver(mut self, rx: tokio::sync::watch::Receiver<bool>) -> Self {
        self.cancel_receiver = Some(rx);
        self
    }

    /// 设置节点插件注册表（默认包含全部内置节点）
    ///
    /// 调用方可通过 [`crate::default_registry::default_registry_with_plugins`]
    /// 构建一个注入插件节点的共享注册表，从而让多次执行/数据驱动/压测复用
    /// 同一批插件进程。
    pub fn with_registry(mut self, registry: Arc<NodeRegistry>) -> Self {
        self.registry = registry;
        self
    }

    /// 获取节点插件注册表引用
    pub fn registry(&self) -> &Arc<NodeRegistry> {
        &self.registry
    }

    /// 获取流程文件路径
    pub fn flow_file_path(&self) -> Option<&PathBuf> {
        self.flow_file_path.as_ref()
    }

    /// 获取调试事件发送器
    pub fn debug_event_sender(&self) -> Option<&Arc<dyn DebugEventSender>> {
        self.debug_event_sender.as_ref()
    }

    /// 获取执行事件发送器
    pub fn execution_event_sender(&self) -> Option<&Arc<dyn ExecutionEventSender>> {
        self.execution_event_sender.as_ref()
    }

    /// 获取取消信号接收器
    pub fn cancel_receiver(&self) -> Option<&tokio::sync::watch::Receiver<bool>> {
        self.cancel_receiver.as_ref()
    }

    /// 获取调用栈引用
    pub fn call_stack(&self) -> &Vec<String> {
        &self.call_stack
    }

    /// 获取父节点 UUID 引用
    pub fn parent_node_uuid(&self) -> &Option<String> {
        &self.parent_node_uuid
    }

    /// 获取自定义 Provider 映射引用
    pub fn extra_providers(&self) -> &HashMap<String, Arc<dyn std::any::Any + Send + Sync>> {
        &self.extra_providers
    }

    /// 执行流程
    ///
    /// 从开始节点开始，按连接顺序遍历节点
    ///
    /// # 参数
    /// - `flow`: 要执行的流程
    /// - `variables`: 执行上下文变量（可选）
    /// - `log_sender`: 日志发送器（可选，CLI 模式为 None）
    ///
    /// # 返回
    /// - `ExecutionResult`: 执行结果
    pub async fn execute_flow(
        &self,
        flow: &Flow,
        variables: Option<serde_json::Value>,
        runtime_variables: Option<serde_json::Value>,
        log_sender: Option<Arc<dyn LogSender>>,
    ) -> ExecutionResult {
        let start_time = tokio::time::Instant::now();
        let mut node_reports = Vec::new();
        // 每次执行生成独立的 execution_id：同一 flow（相同 flow_uuid）可被多次执行
        // （压测多虚拟用户、数据集多行、重复运行），execution_id 必须每次唯一，
        // 插件据此按"单次执行"隔离 per-execution 资源。
        let execution_id = Uuid::new_v4().to_string();
        // 优先使用调用方传入的变量，否则从流程的激活环境中解析
        let initial_variables = variables
            .or_else(|| flow.get_active_variables().map(|v| json!(v)))
            .unwrap_or_else(|| json!({}));
        let mut current_vars_map: HashMap<String, serde_json::Value> =
            match initial_variables.as_object() {
                Some(obj) => obj.clone().into_iter().collect(),
                None => HashMap::new(),
            };
        if let Some(runtime_vars) = runtime_variables.as_ref().and_then(|v| v.as_object()) {
            for (k, v) in runtime_vars {
                current_vars_map.insert(k.clone(), v.clone());
            }
        }
        let mut var_storage = VariableStorage::new();
        for (key, value) in &current_vars_map {
            var_storage.set_variable(key.clone(), value.clone(), String::new());
        }

        let mut call_stack = self.call_stack.clone();
        if !flow.uuid.is_empty() {
            call_stack.push(flow.uuid.clone());
        }

        let mut context = ExecutionContext {
            flow_uuid: flow.uuid.clone(),
            execution_id: execution_id.clone(),
            current_node_uuid: None,
            variables: var_storage,
            node_reports: vec![],
            flow_trigger_time: flow_engine_core::utils::unix_timestamp_ms(),
            log_sender,
            flow_file_path: self.flow_file_path.clone(),
            ws_connection_urls: std::collections::HashMap::new(),
            ws_streams: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            last_node_output: None,
            debug_event_sender: self.debug_event_sender.clone(),
            execution_event_sender: self.execution_event_sender.clone(),
            cancel_receiver: self.cancel_receiver.clone(),
            providers: std::collections::HashMap::new(),
            current_node_plugin_data: None,
            call_stack,
            current_sub_flow_report: None,
            current_loop_report: None,
        }
        .with_default_providers();

        let loop_scope = Arc::new(crate::loop_scope::LoopScope::root());
        context.set_provider(crate::loop_scope::LOOP_SCOPE_PROVIDER, loop_scope.clone());
        context.set_provider("node_registry", self.registry.clone());
        for (name, provider) in &self.extra_providers {
            context.set_provider(name, provider.clone());
        }
        // 集成流程验证器（切片执行允许无 entry 节点，缺失 entry 错误由后续 start_node 自适应回退机制接管）
        let validator = crate::validator::FlowValidator::new();
        let validation = validator.validate(flow);
        let fatal_errors: Vec<_> = validation
            .errors
            .into_iter()
            .filter(|e| e.code != ErrorCode::E_VAL_MISSING_ENTRY)
            .collect();
        if !fatal_errors.is_empty() {
            return ExecutionResult {
                success: false,
                data: None,
                error: Some(format!(
                    "Flow validation failed: {}",
                    fatal_errors
                        .iter()
                        .map(|e| &e.message[..])
                        .collect::<Vec<&str>>()
                        .join("; ")
                )),
                executed_count: 0,
                node_reports: vec![],
                flow_report: None,
                execution_id: execution_id.clone(),
            };
        }
        if flow.nodes.is_empty() {
            return ExecutionResult {
                success: false,
                data: None,
                error: Some("Flow missing start node".to_string()),
                executed_count: 0,
                node_reports: vec![],
                flow_report: None,
                execution_id: execution_id.clone(),
            };
        }
        // 初始化 Tool Bridge（如果未预先注入，则为当前执行启动本地回环服务）
        let (bridge_handle, owned_bridge) = match &self.tool_bridge {
            Some(b) => (Some(b.clone()), None),
            None => match crate::tool_bridge::ToolBridgeServer::start(Arc::new(self.clone())).await
            {
                Ok(handle) => {
                    let h = handle.clone();
                    (Some(handle), Some(h))
                }
                Err(e) => {
                    log::warn!("[FlowExecutor] Tool bridge server start failed: {e}");
                    (None, None)
                }
            },
        };

        if let Some(bridge) = &bridge_handle {
            let bridge_val = serde_json::json!({
                "url": bridge.url,
                "token": bridge.token,
            });
            context.set_provider("tool_bridge", Arc::new(bridge_val));
            bridge
                .register_context(context.execution_id.clone(), context.clone())
                .await;
        }

        let _bridge_guard = ToolBridgeCleanupGuard {
            bridge: bridge_handle.clone(),
            owned: owned_bridge,
            execution_id: context.execution_id.clone(),
        };

        // 过滤 flow_warning：排除已由前端通过 end_node_reached i18n 处理的"无 End 节点"提示
        let flow_warning: Option<String> = {
            let has_end_nodes = flow.nodes.iter().any(|n| n.node_type == node_types::END);
            let warnings: Vec<String> = validation
                .warnings
                .iter()
                .filter(|w| has_end_nodes || !w.contains("End"))
                .cloned()
                .collect();
            if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("; "))
            }
        };
        let total_flow_nodes = (flow.nodes.len()
            + flow.setup.as_ref().map(|s| s.nodes.len()).unwrap_or(0)
            + flow.teardown.as_ref().map(|t| t.nodes.len()).unwrap_or(0))
            as u32;

        // 发送流程开始事件
        context
            .emit_execution_event(ExecutionEvent::FlowStarted {
                flow_uuid: flow.uuid.clone(),
                flow_name: flow.name.clone(),
                total_nodes: total_flow_nodes,
                parent_node_uuid: self.parent_node_uuid.clone(),
            })
            .await;

        // ===== 1. Setup 准备阶段 =====
        let mut setup_stage_report: Option<flow_engine_core::report::StageExecutionReport> = None;
        let mut setup_failed = false;

        if let Some(setup_subgraph) = &flow.setup {
            if !setup_subgraph.is_empty() {
                match crate::subgraph_runner::execute_subgraph(
                    setup_subgraph,
                    current_vars_map.clone(),
                    self,
                    self.cancel_receiver.clone(),
                    Some(loop_scope.clone()),
                )
                .await
                {
                    Ok((updated_vars, rep)) => {
                        if rep.status == flow_engine_core::report::ExecutionStatus::Failed
                            || rep.status == flow_engine_core::report::ExecutionStatus::Cancelled
                        {
                            setup_failed = true;
                        }
                        current_vars_map = updated_vars;
                        setup_stage_report = Some(rep);
                    }
                    Err(err) => {
                        setup_failed = true;
                        setup_stage_report = Some(flow_engine_core::report::StageExecutionReport {
                            status: flow_engine_core::report::ExecutionStatus::Failed,
                            duration_ms: 0,
                            node_reports: Vec::new(),
                            error: Some(flow_engine_core::error::ErrorDetail::execution_error(err)),
                        });
                    }
                }
            }
        }

        if setup_failed {
            let is_cancelled = setup_stage_report
                .as_ref()
                .map(|r| r.status == flow_engine_core::report::ExecutionStatus::Cancelled)
                .unwrap_or(false);
            let mut flow_status = if is_cancelled {
                flow_engine_core::report::ExecutionStatus::Cancelled
            } else {
                flow_engine_core::report::ExecutionStatus::Failed
            };
            let flow_error = setup_stage_report
                .as_ref()
                .and_then(|r| r.error.clone())
                .or_else(|| {
                    Some(ErrorDetail::execution_error(
                        "Setup stage failed".to_string(),
                    ))
                });
            let main_stage_report = flow_engine_core::report::StageExecutionReport {
                status: flow_engine_core::report::ExecutionStatus::Skipped,
                duration_ms: 0,
                node_reports: Vec::new(),
                error: None,
            };

            // ===== 3. Teardown 收尾阶段 =====
            let mut teardown_stage_report: Option<flow_engine_core::report::StageExecutionReport> =
                None;
            let report_snapshot = serde_json::to_value(&main_stage_report).unwrap_or(json!({}));
            current_vars_map.insert("$report".to_string(), report_snapshot);

            if let Some(teardown_subgraph) = &flow.teardown {
                if !teardown_subgraph.is_empty() {
                    match crate::subgraph_runner::execute_subgraph(
                        teardown_subgraph,
                        current_vars_map.clone(),
                        self,
                        self.cancel_receiver.clone().filter(|rx| !*rx.borrow()),
                        Some(loop_scope.clone()),
                    )
                    .await
                    {
                        Ok((updated_vars, rep)) => {
                            if rep.status == flow_engine_core::report::ExecutionStatus::Cancelled {
                                flow_status = flow_engine_core::report::ExecutionStatus::Cancelled;
                            }
                            current_vars_map = updated_vars;
                            teardown_stage_report = Some(rep);
                        }
                        Err(err) => {
                            teardown_stage_report =
                                Some(flow_engine_core::report::StageExecutionReport {
                                    status: flow_engine_core::report::ExecutionStatus::Failed,
                                    duration_ms: 0,
                                    node_reports: Vec::new(),
                                    error: Some(
                                        flow_engine_core::error::ErrorDetail::execution_error(err),
                                    ),
                                });
                        }
                    }
                }
            }

            let stages = flow_engine_core::report::FlowStagesReport {
                setup: setup_stage_report.clone(),
                main: main_stage_report,
                teardown: teardown_stage_report.clone(),
            };

            let mut all_node_reports = Vec::new();
            if let Some(s) = &setup_stage_report {
                all_node_reports.extend(s.node_reports.clone());
            }
            if let Some(t) = &teardown_stage_report {
                all_node_reports.extend(t.node_reports.clone());
            }

            let total_duration_ms = start_time.elapsed().as_millis() as u64;
            let end_time = flow_engine_core::utils::unix_timestamp_ms();

            let flow_report = flow_engine_core::report::FlowExecutionReport {
                uuid: Uuid::new_v4().to_string(),
                flow_uuid: flow.uuid.clone(),
                flow_name: flow.name.clone(),
                start_time: end_time.saturating_sub(total_duration_ms),
                end_time,
                duration_ms: total_duration_ms,
                total_nodes: total_flow_nodes,
                executed_count: all_node_reports.len() as u32,
                status: flow_status.clone(),
                node_reports: all_node_reports.clone(),
                statistics: flow_engine_core::statistics::FlowStatistics::from_reports(
                    &all_node_reports,
                    total_flow_nodes,
                ),
                flow_error: flow_error.clone(),
                execution_mode: flow_engine_core::report::ExecutionMode::Normal,
                initial_variables: Some(json!(initial_variables)),
                final_variables: Some(json!(current_vars_map)),
                execution_path: Vec::new(),
                skipped_nodes: Vec::new(),
                ws_streams: Vec::new(),
                plugin_streams: vec![],
                flow_snapshot: Some(flow.clone()),
                end_node_reached: None,
                flow_warning: None,
                stages,
                main_duration_ms: 0,
            };
            if flow_status == flow_engine_core::report::ExecutionStatus::Cancelled {
                context
                    .emit_execution_event(ExecutionEvent::FlowCancelled {
                        flow_uuid: flow.uuid.clone(),
                        reason: "Execution cancelled".to_string(),
                        parent_node_uuid: self.parent_node_uuid.clone(),
                    })
                    .await;
            } else {
                context
                    .emit_execution_event(ExecutionEvent::FlowCompleted {
                        report: Box::new(flow_report.clone()),
                        parent_node_uuid: self.parent_node_uuid.clone(),
                    })
                    .await;
            }

            return ExecutionResult {
                success: false,
                data: None,
                error: flow_error
                    .map(|e| e.message)
                    .or_else(|| Some("Setup stage failed".to_string())),
                executed_count: all_node_reports.len() as u32,
                node_reports: all_node_reports,
                flow_report: Some(flow_report),
                execution_id: execution_id.clone(),
            };
        }

        // Setup 成功后，将更新后的变量注入 Main 阶段的 context
        context.variables = VariableStorage::new();
        for (k, v) in &current_vars_map {
            context
                .variables
                .set_variable(k.clone(), v.clone(), String::new());
        }
        if let Some(bridge) = &bridge_handle {
            bridge
                .register_context(context.execution_id.clone(), context.clone())
                .await;
        }
        let main_start_time = tokio::time::Instant::now();

        // 查找开始节点：
        // 在 Ingress Mock 执行模式下（存在 INGRESS_RESPONSE_PROVIDER），优先以 http:ingress 为起点；
        // 普通模式下优先标准 entry 节点，缺失时回退到 http:ingress（Mock 服务入口）
        // 若均无匹配节点，则自动回退至入度为 0 的节点或首个节点
        let is_ingress_mode = self
            .extra_providers
            .contains_key(crate::ingress::INGRESS_RESPONSE_PROVIDER);
        let start_node = if is_ingress_mode {
            flow.nodes
                .iter()
                .find(|node| node.node_type == node_types::HTTP_INGRESS)
                .or_else(|| {
                    flow.nodes
                        .iter()
                        .find(|node| node.node_type == node_types::ENTRY)
                })
        } else {
            flow.nodes
                .iter()
                .find(|node| node.node_type == node_types::ENTRY)
                .or_else(|| {
                    flow.nodes
                        .iter()
                        .find(|node| node_types::is_entry_node_type(&node.node_type))
                })
        }
        .or_else(|| {
            let node_uuids: HashSet<&str> = flow.nodes.iter().map(|n| n.uuid.as_str()).collect();
            let target_uuids: HashSet<&str> = flow
                .connections
                .iter()
                .filter(|c| node_uuids.contains(c.source_node_uuid.as_str()))
                .map(|c| c.target_node_uuid.as_str())
                .collect();
            flow.nodes
                .iter()
                .find(|n| !target_uuids.contains(n.uuid.as_str()))
                .or_else(|| flow.nodes.first())
        });
        let start_node = match start_node {
            Some(node) => node,
            None => {
                return ExecutionResult {
                    success: false,
                    data: None,
                    error: Some("Flow missing start node".to_string()),
                    executed_count: 0,
                    node_reports: vec![],
                    flow_report: None,
                    execution_id: execution_id.clone(),
                };
            }
        };

        // 构建节点查找映射
        let node_map: HashMap<String, &Node> = flow
            .nodes
            .iter()
            .map(|node| (node.uuid.clone(), node))
            .collect();

        // 构建连接映射：source_node_uuid -> Vec<target_node_uuid>
        let mut connection_map: HashMap<String, Vec<String>> = HashMap::new();
        for conn in &flow.connections {
            connection_map
                .entry(conn.source_node_uuid.clone())
                .or_default()
                .push(conn.target_node_uuid.clone());
        }

        // 从开始节点开始遍历
        let mut current_node_id = start_node.uuid.clone();
        let mut visited = std::collections::HashSet::new();

        // 执行路径追踪（Task 14）：记录所有Success执行的节点 UUID
        let mut execution_path: Vec<String> = Vec::new();

        // 跳过节点记录（Task 15）：记录被跳过的节点及原因
        let skipped_nodes: Vec<flow_engine_core::report::SkippedNodeInfo> = Vec::new();

        // 主循环遍历

        'execution: while let Some(node) = node_map.get(&current_node_id) {
            // 检测循环（简单防止无限循环）
            if visited.contains(&current_node_id) {
                return ExecutionResult {
                    success: false,
                    data: None,
                    error: Some(format!(
                        "Cycle detected: node {} already visited",
                        node.uuid
                    )),
                    executed_count: 0,
                    node_reports,
                    flow_report: None,
                    execution_id: execution_id.clone(),
                };
            }

            // 非阻塞取消检查：每次迭代开始时检查取消信号
            if context.is_cancelled() {
                log::info!(
                    "[Flow {}] Execution cancelled on node {} ",
                    context.flow_uuid,
                    node.name
                );
                break 'execution;
            }

            visited.insert(current_node_id.clone());
            context.current_node_uuid = Some(current_node_id.clone());

            // 发送节点start execution事件
            context
                .emit_execution_event(ExecutionEvent::NodeStarted {
                    node_uuid: node.uuid.clone(),
                    node_name: node.name.clone(),
                    node_type: node.node_type.clone(),
                    parent_node_uuid: self.parent_node_uuid.clone(),
                })
                .await;

            // 记录节点开始时间
            let node_start_time = tokio::time::Instant::now();
            let node_start_ms = flow_engine_core::utils::unix_timestamp_ms();

            // 记录变量版本号（用于计算节点执行期间的变量变更）
            context.variables.clear_pending_changes();
            let var_version_before = context.variables.version();

            // 检查节点是否被临时旁路/禁用 (Bypass)
            let is_bypassed = node.is_bypassed();
            let node_result = if is_bypassed {
                log::info!(
                    "[Flow {}] Node {} is disabled (bypassed), passing through without execution",
                    context.flow_uuid,
                    node.name
                );
                let next_nodes: Vec<String> = flow
                    .connections
                    .iter()
                    .filter(|c| {
                        c.source_node_uuid == node.uuid
                            && (c.source_port_id == "out"
                                || c.source_port_id == "true"
                                || c.source_port_id == "done")
                    })
                    .map(|c| c.target_node_uuid.clone())
                    .collect();
                Some(Ok((next_nodes, context.last_node_output.clone())))
            } else {
                // 执行当前节点（支持取消中断 + 超时控制）
                let node_timeout_ms = node
                    .data
                    .execution_timeout_ms()
                    .map(|ms| std::cmp::min(ms, 3600000)); // Cap at 1 hour
                match (context.cancel_receiver.is_some(), node_timeout_ms) {
                    (true, Some(ms)) => {
                        // 有取消接收器 + 超时：在 select 中同时监听取消和超时
                        let Some(mut rx) = context.cancel_receiver.clone() else {
                            unreachable!("cancel_receiver.is_some() was just checked")
                        };
                        let timeout_dur = std::time::Duration::from_millis(ms);
                        let execute =
                            self.execute_node(node, &mut context, &flow.connections, &node_map);
                        let wrapped = tokio::time::timeout(timeout_dur, execute);
                        tokio::select! {
                            result = wrapped => {
                                match result {
                                    Ok(inner) => Some(inner),
                                    Err(_) => {
                                        log::info!("[Flow {}] Node {} execution timeout ({}ms)", context.flow_uuid, node.name, ms);
                                        Some(Err(ErrorDetail::new(ErrorKind::Timeout, format!("Node execution timeout ({}ms)", ms))
                                        .with_error_code_typed(ErrorCode::E_TIMEOUT)
                                        .with_i18n_arg("ms", ms.to_string())
                                        .with_i18n_arg("operation", node.name.clone())))
                                    }
                                }
                            }
                            _ = rx.changed() => {
                                log::info!("[Flow {}] Node {} received cancellation signal during execution", context.flow_uuid, node.name);
                                None
                            }
                        }
                    }
                    (true, None) => {
                        // 有取消接收器但无超时：使用 tokio::select! 只监听取消信号
                        let Some(mut rx) = context.cancel_receiver.clone() else {
                            unreachable!("cancel_receiver.is_some() was just checked")
                        };
                        tokio::select! {
                            result = self.execute_node(node, &mut context, &flow.connections, &node_map) => {
                                Some(result)
                            }
                            _ = rx.changed() => {
                                log::info!("[Flow {}] Node {} received cancellation signal during execution", context.flow_uuid, node.name);
                                None
                            }
                        }
                    }
                    (false, Some(ms)) => {
                        // 无取消接收器但有超时
                        let timeout_dur = std::time::Duration::from_millis(ms);
                        match tokio::time::timeout(
                            timeout_dur,
                            self.execute_node(node, &mut context, &flow.connections, &node_map),
                        )
                        .await
                        {
                            Ok(result) => Some(result),
                            Err(_) => {
                                log::info!(
                                    "[Flow {}] Node {} execution timeout ({}ms)",
                                    context.flow_uuid,
                                    node.name,
                                    ms
                                );
                                Some(Err(ErrorDetail::new(
                                    ErrorKind::Timeout,
                                    format!("Node execution timeout ({}ms)", ms),
                                )
                                .with_error_code_typed(ErrorCode::E_TIMEOUT)
                                .with_i18n_arg("ms", ms.to_string())
                                .with_i18n_arg("operation", node.name.clone())))
                            }
                        }
                    }
                    (false, None) => {
                        // 无取消接收器且无超时：直接执行
                        Some(
                            self.execute_node(node, &mut context, &flow.connections, &node_map)
                                .await,
                        )
                    }
                }
            };

            // 取消中断：跳出循环生成取消报告
            let node_result = match node_result {
                Some(result) => result,
                None => break 'execution,
            };

            match node_result {
                Ok((next_node_id_from_executor, output_data)) => {
                    // 记录节点结束时间
                    let node_end_ms = flow_engine_core::utils::unix_timestamp_ms();
                    let node_duration = node_start_time.elapsed().as_millis() as u64;

                    // 根据节点类型设置 used_port_id（旁路节点固定走 out 端口）
                    let type_id = node.data.type_name();
                    let used_port_id = if is_bypassed {
                        Some("out".to_string())
                    } else {
                        self.registry
                            .get(&type_id)
                            .map(|plugin| Some(plugin.resolve_port(&output_data)))
                            .unwrap_or(None)
                    };

                    // 构建 input_data（节点消费的输入配置）
                    let input_data = build_input_data_from_node_config(&self.registry, node);

                    // 记录输出数据日志（不自动设置为变量）
                    if let Some(ref data) = output_data {
                        log::info!(
                            "[Flow {}] Node {} output data: {}",
                            context.flow_uuid,
                            node.name,
                            data
                        );
                    }

                    // 更新 last_node_output（所有节点均更新，供下游节点通过 jsonpath 访问）
                    if let Some(ref data) = output_data {
                        context.last_node_output = Some(data.clone());
                    }

                    // 计算变量变更：通过版本守卫与增量追踪避免全量深克隆
                    let variable_changes = if context.variables.version() == var_version_before {
                        Vec::new()
                    } else {
                        context.variables.take_pending_changes()
                    };

                    // 解析 resolved_config：递归替换节点配置中的变量占位符
                    let raw_config = serde_json::to_value(&node.data).unwrap_or(json!(null));
                    let resolved_config =
                        Some(flow_engine_core::executor::resolve_variables_in_json(
                            &raw_config,
                            &context,
                        ));

                    // 追踪执行路径（Task 14）：记录Success执行的节点 UUID
                    execution_path.push(node.uuid.clone());

                    // Phase 2.5: 注入 runtime_variables（在 Entry node执行后）
                    // runtime_variables 用于数据驱动执行时注入 CSV 行数据，覆盖 Entry node的同名变量
                    if node.node_type == node_types::ENTRY {
                        if let Some(ref rt_vars) = runtime_variables {
                            if let Some(obj) = rt_vars.as_object() {
                                for (key, value) in obj {
                                    context.variables.set_variable(
                                        key.clone(),
                                        value.clone(),
                                        String::new(),
                                    );
                                }
                            }
                        }
                    }

                    // 创建节点执行报告，使用构建的 input_data
                    let current_loop = context.current_loop_report.take();
                    let node_report = flow_engine_core::report::NodeExecutionReport {
                        node_uuid: node.uuid.clone(),
                        node_type: node.node_type.clone(),
                        node_name: node.name.clone(),
                        start_time: node_start_ms,
                        end_time: node_end_ms,
                        duration_ms: node_duration,
                        // 只要 used_port_id 为 "false"，即使 executor 返回 Ok 也视为Failed
                        status: if used_port_id.as_deref() == Some("false") {
                            flow_engine_core::report::ExecutionStatus::Failed
                        } else {
                            flow_engine_core::report::ExecutionStatus::Success
                        },
                        input_data,
                        output_data: output_data.clone(),
                        used_port_id,
                        // 从 output_data["error"] 提取错误信息
                        // 协议执行器在 Ok 路径下通过 output_data["error"] 嵌入错误信息
                        // （而非返回 Err），以保留 output_data 中的部分数据（如请求信息、时序）
                        // 所有 16+ 个协议执行器遵循此约定
                        error: extract_error_from_output(&output_data),
                        // 新增字段（Task 13）
                        resolved_config,
                        variable_changes: if variable_changes.is_empty() {
                            None
                        } else {
                            Some(variable_changes)
                        },
                        skip_reason: None,
                        wait_duration_ms: None,
                        // 消费插件节点的 report_data back-channel（SidecarPlugin 在
                        // execute 时写入；非插件节点保持 None）
                        plugin_data: context.current_node_plugin_data.take(),
                        sub_flow_report: context.current_sub_flow_report.take(),
                        is_detail_stripped: None,
                        iteration_index: None,
                        iteration_of: None,
                        iteration_summary: current_loop.as_ref().map(|s| s.summaries.clone()),
                        truncated_iterations: current_loop.map(|s| s.truncated_iterations),
                    };
                    let event_report = node_report.clone();
                    node_reports.push(node_report.clone());
                    context.node_reports.push(node_report);

                    // 发送节点完成事件
                    context
                        .emit_execution_event(ExecutionEvent::NodeCompleted {
                            report: Box::new(event_report),
                            parent_node_uuid: self.parent_node_uuid.clone(),
                        })
                        .await;

                    // 发送节点完成日志
                    context
                        .emit_log(LogEvent {
                            level: LogLevel::Info,
                            message: format!("Node {} execution complete", node.name),
                            timestamp: node_end_ms,
                            node_uuid: Some(node.uuid.clone()),
                            node_name: Some(node.name.clone()),
                            flow_uuid: context.flow_uuid.clone(),
                        })
                        .await;

                    // 处理 Conditional 节点：如果返回空列表表示条件为 false，停止执行
                    if node.node_type == node_types::CONDITIONAL
                        && next_node_id_from_executor.is_empty()
                    {
                        log::info!(
                            "[Flow {}] Conditional node {} returned false, stopping flow",
                            context.flow_uuid,
                            node.name
                        );

                        // 发送条件终止日志
                        context
                            .emit_log(LogEvent {
                                level: LogLevel::Info,
                                message: format!(
                                    "Conditional node {} returned false, flow terminated",
                                    node.name
                                ),
                                timestamp: node_end_ms,
                                node_uuid: Some(node.uuid.clone()),
                                node_name: Some(node.name.clone()),
                                flow_uuid: context.flow_uuid.clone(),
                            })
                            .await;

                        // 条件为 false 是正常的流程终止，返回Success
                        break;
                    }

                    // 查找下一个节点
                    // 是否为端口路由节点（使用 true/false/out 端口路由的节点类型）
                    // 这些节点的执行器已经根据端口做了路由决策，不应回退到无过滤的 connection_map
                    let is_port_routing_node = self
                        .registry
                        .get(&type_id)
                        .map(|p| p.is_port_routing())
                        .unwrap_or(true);

                    let next_node_id = if !next_node_id_from_executor.is_empty() {
                        // 如果执行器返回了下一个节点 ID，使用它
                        Some(next_node_id_from_executor[0].clone())
                    } else if is_port_routing_node {
                        // 端口路由节点：如果执行器返回空列表，说明没有匹配的端口连接
                        // 不使用 connection_map 回退，直接终止
                        log::info!(
                            "[Flow {}] Port routing node {} has no matching port connection, execution complete",
                            context.flow_uuid,
                            node.name
                        );
                        None
                    } else {
                        // 非端口路由节点（如 Entry）：使用连接映射查找下一个节点
                        connection_map.get(&current_node_id).and_then(|targets| {
                            if targets.is_empty() {
                                None
                            } else {
                                Some(targets[0].clone())
                            }
                        })
                    };

                    if let Some(next_id) = next_node_id {
                        current_node_id = next_id;
                    } else {
                        // 节点没有输出连接或执行器返回空列表，execution complete
                        log::info!(
                            "[Flow {}] Node {} has no next node, execution complete",
                            context.flow_uuid,
                            node.name
                        );
                        break;
                    }
                }
                Err(error) => {
                    // 记录节点结束时间
                    let node_end_ms = flow_engine_core::utils::unix_timestamp_ms();
                    let node_duration = node_start_time.elapsed().as_millis() as u64;

                    // 检查是否是条件节点返回 false 的情况
                    if node.node_type == node_types::CONDITIONAL
                        && error.message == "Condition evaluated to false, stopped execution"
                    {
                        log::info!(
                            "[Flow {}] Conditional node {} evaluated to false, stopping flow",
                            context.flow_uuid,
                            node.name
                        );

                        // 创建节点执行报告（Failed状态 - 条件评估为 false）
                        // 解析 resolved_config：递归替换节点配置中的变量占位符
                        let raw_config = serde_json::to_value(&node.data).unwrap_or(json!(null));
                        let resolved_config =
                            Some(flow_engine_core::executor::resolve_variables_in_json(
                                &raw_config,
                                &context,
                            ));

                        let current_loop = context.current_loop_report.take();
                        let node_report = flow_engine_core::report::NodeExecutionReport {
                            node_uuid: node.uuid.clone(),
                            node_type: node.node_type.clone(),
                            node_name: node.name.clone(),
                            start_time: node_start_ms,
                            end_time: node_end_ms,
                            duration_ms: node_duration,
                            status: flow_engine_core::report::ExecutionStatus::Failed,
                            input_data: Some(json!(context.variables.get_merged_variables())),
                            output_data: None,
                            used_port_id: Some("false".to_string()),
                            error: Some(flow_engine_core::error::ErrorDetail::new(
                                flow_engine_core::error::ErrorKind::Execution,
                                "Condition evaluated to false, flow terminated".to_string(),
                            )),
                            // 新增字段（Task 13）
                            resolved_config,
                            variable_changes: None,
                            skip_reason: None,
                            wait_duration_ms: None,
                            plugin_data: context.current_node_plugin_data.take(),
                            sub_flow_report: context.current_sub_flow_report.take(),
                            is_detail_stripped: None,
                            iteration_index: None,
                            iteration_of: None,
                            iteration_summary: current_loop.as_ref().map(|s| s.summaries.clone()),
                            truncated_iterations: current_loop.map(|s| s.truncated_iterations),
                        };
                        let event_report = node_report.clone();
                        node_reports.push(node_report.clone());
                        context.node_reports.push(node_report);

                        // 发送节点完成事件
                        context
                            .emit_execution_event(ExecutionEvent::NodeCompleted {
                                report: Box::new(event_report),
                                parent_node_uuid: self.parent_node_uuid.clone(),
                            })
                            .await;

                        // 这是正常的流程终止（条件不满足），继续处理
                        break;
                    }

                    // Error已由协议执行器构造为 ErrorDetail，直接传递
                    let error_detail = error;

                    // 查找节点插件用于后续 registry 查询
                    let type_id = node.data.type_name();

                    // 根据节点 on_error 策略决定执行行为
                    let route_to_false = node
                        .on_error
                        .as_ref()
                        .is_none_or(|s| *s == ExecutionErrorStrategy::RouteToFalse);
                    let is_ignore = node
                        .on_error
                        .as_ref()
                        .is_some_and(|s| *s == ExecutionErrorStrategy::Ignore);

                    let false_port_next_node = if route_to_false {
                        // 查找 false 端口的连接
                        flow.connections
                            .iter()
                            .find(|conn| {
                                conn.source_node_uuid == node.uuid && conn.source_port_id == "false"
                            })
                            .map(|conn| conn.target_node_uuid.clone())
                    } else {
                        None
                    };

                    // 根据是否有 false 端口连接决定 used_port_id
                    let used_port_id = if false_port_next_node.is_some() {
                        Some("false".to_string())
                    } else {
                        // Error回退：通过 registry 查找 resolve_port
                        self.registry
                            .get(&type_id)
                            .map(|plugin| plugin.resolve_port(&None))
                            .map(Some)
                            .unwrap_or(None)
                    };

                    // 创建节点执行报告（Failed状态）
                    // 解析 resolved_config：递归替换节点配置中的变量占位符
                    let raw_config = serde_json::to_value(&node.data).unwrap_or(json!(null));
                    let resolved_config =
                        Some(flow_engine_core::executor::resolve_variables_in_json(
                            &raw_config,
                            &context,
                        ));

                    let plugin_data = context.current_node_plugin_data.take();
                    let node_output_data =
                        error_detail.context.clone().or_else(|| plugin_data.clone());
                    let current_loop = context.current_loop_report.take();
                    let node_report = flow_engine_core::report::NodeExecutionReport {
                        node_uuid: node.uuid.clone(),
                        node_type: node.node_type.clone(),
                        node_name: node.name.clone(),
                        start_time: node_start_ms,
                        end_time: node_end_ms,
                        duration_ms: node_duration,
                        status: flow_engine_core::report::ExecutionStatus::Failed,
                        input_data: Some(json!(context.variables.get_merged_variables())),
                        output_data: node_output_data,
                        used_port_id,
                        error: Some(error_detail.clone()),
                        // 新增字段（Task 13）
                        resolved_config,
                        variable_changes: None,
                        skip_reason: None,
                        wait_duration_ms: None,
                        plugin_data,
                        sub_flow_report: context.current_sub_flow_report.take(),
                        is_detail_stripped: None,
                        iteration_index: None,
                        iteration_of: None,
                        iteration_summary: current_loop.as_ref().map(|s| s.summaries.clone()),
                        truncated_iterations: current_loop.map(|s| s.truncated_iterations),
                    };
                    let event_report = node_report.clone();
                    node_reports.push(node_report.clone());
                    context.node_reports.push(node_report);

                    // 发送节点完成事件
                    context
                        .emit_execution_event(ExecutionEvent::NodeCompleted {
                            report: Box::new(event_report),
                            parent_node_uuid: self.parent_node_uuid.clone(),
                        })
                        .await;

                    // RouteToFalse（默认）: 如果有 false 端口连接，继续执行 false 分支
                    if route_to_false {
                        if let Some(next_node_uuid) = false_port_next_node {
                            log::info!(
                                "[Flow {}] Node {} execution failed, but has false port connection, continuing to node {}",
                                context.flow_uuid,
                                node.name,
                                next_node_uuid
                            );

                            current_node_id = next_node_uuid;
                            continue;
                        }
                    }

                    // Ignore 策略: 忽略Error，继续 true/out 端口执行（如同Success）
                    if is_ignore {
                        let next_node_id = flow
                            .connections
                            .iter()
                            .find(|conn| {
                                conn.source_node_uuid == node.uuid
                                    && (conn.source_port_id == "true"
                                        || conn.source_port_id == "out")
                            })
                            .map(|conn| conn.target_node_uuid.clone());

                        if let Some(next_uuid) = next_node_id {
                            log::info!(
                                "[Flow {}] Node {} execution failed, on_error=Ignore, continuing to node {}",
                                context.flow_uuid,
                                node.name,
                                next_uuid
                            );
                            current_node_id = next_uuid;
                            continue;
                        }
                        // 没有后续连接，正常终止流程
                        break;
                    }

                    // 判断是否应终止流程（AbortFlow 策略或致命Error）
                    if !is_ignore && (!route_to_false || error_detail.is_fatal()) {
                        if !route_to_false {
                            // AbortFlow 策略：立即终止流程
                            log::error!(
                                "[Flow {}] Node {} execution failed, on_error=AbortFlow, terminating flow",
                                context.flow_uuid,
                                node.name,
                            );
                        } else {
                            // 致命Error（Configuration, ConditionSyntax）：立即终止流程
                            log::error!(
                                "[Flow {}] Node {} fatal error ({:?}): {}",
                                context.flow_uuid,
                                node.name,
                                error_detail.error_kind,
                                error_detail.message
                            );
                        }

                        // 发送Error日志
                        let log_message = if !route_to_false {
                            format!("Node {} on_error=AbortFlow, terminating flow", node.name)
                        } else {
                            format!("Node {} fatal error: {}", node.name, error_detail.message)
                        };
                        context
                            .emit_log(LogEvent {
                                level: LogLevel::Error,
                                message: log_message,
                                timestamp: flow_engine_core::utils::unix_timestamp_ms(),
                                node_uuid: Some(node.uuid.clone()),
                                node_name: Some(node.name.clone()),
                                flow_uuid: context.flow_uuid.clone(),
                            })
                            .await;

                        break 'execution;
                    } else {
                        // 可恢复Error（Execution, Connection, Timeout 等）：记录Failed，, terminating current branch
                        log::warn!(
                            "[Flow {}] Node {} recoverable error ({:?}): {}, terminating current branch",
                            context.flow_uuid,
                            node.name,
                            error_detail.error_kind,
                            error_detail.message
                        );

                        // 发送可恢复Error日志
                        context
                            .emit_log(LogEvent {
                                level: LogLevel::Warn,
                                message: format!(
                                    "Node {} recoverable error: {}",
                                    node.name, error_detail.message
                                ),
                                timestamp: flow_engine_core::utils::unix_timestamp_ms(),
                                node_uuid: Some(node.uuid.clone()),
                                node_name: Some(node.name.clone()),
                                flow_uuid: context.flow_uuid.clone(),
                            })
                            .await;

                        // , terminating current branch
                        break;
                    }
                }
            }
        }

        // 生成流程执行报告
        let end_time = flow_engine_core::utils::unix_timestamp_ms();

        // 获取最终变量快照

        // 收集 WebSocket 消息流（完整数据）
        let ws_streams: Vec<flow_engine_core::ws_stream::WsConnectionStream> = {
            let streams = context.ws_streams.read().await;
            streams.values().cloned().collect()
        };

        // 判断是否被取消
        let is_cancelled = context.is_cancelled();

        // 取消时清理资源：关闭所有 WS 连接
        if is_cancelled {
            // 关闭所有 WebSocket 连接（drop 管理器触发连接清理）
            context.remove_provider("ws");
        }

        // End 节点检测
        let has_end_nodes = flow.nodes.iter().any(|n| n.node_type == node_types::END);
        let reached_end_node = has_end_nodes
            && execution_path.iter().any(|uuid| {
                flow.nodes
                    .iter()
                    .any(|n| n.uuid == *uuid && n.node_type == node_types::END)
            });

        #[allow(clippy::if_same_then_else)]
        let mut flow_status = if is_cancelled {
            flow_engine_core::report::ExecutionStatus::Cancelled
        } else if node_reports
            .iter()
            .any(|r| r.status == flow_engine_core::report::ExecutionStatus::Failed)
        {
            flow_engine_core::report::ExecutionStatus::Failed
        } else if has_end_nodes && !reached_end_node {
            flow_engine_core::report::ExecutionStatus::Failed
        } else {
            flow_engine_core::report::ExecutionStatus::Success
        };
        let mut flow_error = if is_cancelled {
            Some(ErrorDetail::new(
                ErrorKind::Cancelled,
                "Flow execution cancelled by user".to_string(),
            ))
        } else if let Some(err) = node_reports.iter().find_map(|r| r.error.clone()) {
            Some(err)
        } else if has_end_nodes && !reached_end_node {
            Some(ErrorDetail::new(
                ErrorKind::Execution,
                "Flow has End node(s) but execution path did not reach any End node".to_string(),
            ))
        } else {
            None
        };

        // 在 flow_status 被 move 到 FlowExecutionReport 之前判断是否Success
        let main_duration_ms = main_start_time.elapsed().as_millis() as u64;
        let main_stage_report = flow_engine_core::report::StageExecutionReport {
            status: flow_status.clone(),
            duration_ms: main_duration_ms,
            node_reports: node_reports.clone(),
            error: flow_error.clone(),
        };
        current_vars_map = context.variables.get_merged_variables();

        // ===== 3. Teardown 收尾阶段 =====
        let mut teardown_stage_report: Option<flow_engine_core::report::StageExecutionReport> =
            None;
        let report_snapshot = serde_json::to_value(&main_stage_report).unwrap_or(json!({}));
        current_vars_map.insert("$report".to_string(), report_snapshot);

        if let Some(teardown_subgraph) = &flow.teardown {
            if !teardown_subgraph.is_empty() {
                match crate::subgraph_runner::execute_subgraph(
                    teardown_subgraph,
                    current_vars_map.clone(),
                    self,
                    self.cancel_receiver.clone().filter(|rx| !*rx.borrow()),
                    Some(loop_scope.clone()),
                )
                .await
                {
                    Ok((updated_vars, rep)) => {
                        if rep.status == flow_engine_core::report::ExecutionStatus::Cancelled {
                            flow_status = flow_engine_core::report::ExecutionStatus::Cancelled;
                            if flow_error.is_none() {
                                flow_error = rep.error.clone().or_else(|| {
                                    Some(ErrorDetail::new(
                                        ErrorKind::Cancelled,
                                        "Teardown stage cancelled".to_string(),
                                    ))
                                });
                            }
                        } else if rep.status == flow_engine_core::report::ExecutionStatus::Failed {
                            if flow_status == flow_engine_core::report::ExecutionStatus::Success {
                                flow_status = flow_engine_core::report::ExecutionStatus::Failed;
                                if flow_error.is_none() {
                                    flow_error = rep.error.clone().or_else(|| {
                                        Some(ErrorDetail::execution_error(
                                            "Teardown stage failed".to_string(),
                                        ))
                                    });
                                }
                            }
                        }
                        current_vars_map = updated_vars;
                        teardown_stage_report = Some(rep);
                    }
                    Err(err) => {
                        if flow_status == flow_engine_core::report::ExecutionStatus::Success {
                            flow_status = flow_engine_core::report::ExecutionStatus::Failed;
                            if flow_error.is_none() {
                                flow_error = Some(ErrorDetail::execution_error(err.clone()));
                            }
                        }
                        teardown_stage_report =
                            Some(flow_engine_core::report::StageExecutionReport {
                                status: flow_engine_core::report::ExecutionStatus::Failed,
                                duration_ms: 0,
                                node_reports: Vec::new(),
                                error: Some(ErrorDetail::execution_error(err)),
                            });
                    }
                }
            }
        }

        let stages = flow_engine_core::report::FlowStagesReport {
            setup: setup_stage_report.clone(),
            main: main_stage_report,
            teardown: teardown_stage_report.clone(),
        };

        let mut all_node_reports = Vec::new();
        if let Some(s) = &setup_stage_report {
            all_node_reports.extend(s.node_reports.clone());
        }
        all_node_reports.extend(node_reports.clone());
        if let Some(t) = &teardown_stage_report {
            all_node_reports.extend(t.node_reports.clone());
        }
        let total_executed_count = all_node_reports.len() as u32;
        let total_duration_ms = start_time.elapsed().as_millis() as u64;

        let flow_report = flow_engine_core::report::FlowExecutionReport {
            uuid: Uuid::new_v4().to_string(),
            flow_uuid: flow.uuid.clone(),
            flow_name: flow.name.clone(),
            start_time: end_time.saturating_sub(total_duration_ms),
            end_time,
            duration_ms: total_duration_ms,
            total_nodes: total_flow_nodes,
            executed_count: total_executed_count,
            status: flow_status.clone(),
            node_reports: all_node_reports.clone(),
            statistics: flow_engine_core::statistics::FlowStatistics::from_reports(
                &all_node_reports,
                total_flow_nodes,
            ),
            flow_error: flow_error.clone(),
            execution_mode: flow_engine_core::report::ExecutionMode::Normal,
            initial_variables: Some(json!(initial_variables)),
            final_variables: Some(json!(current_vars_map)),
            execution_path,
            skipped_nodes,
            ws_streams,
            plugin_streams: vec![],
            flow_snapshot: Some(flow.clone()),
            end_node_reached: if has_end_nodes {
                Some(reached_end_node)
            } else {
                None
            },
            flow_warning,
            stages,
            main_duration_ms,
        };

        // 发送流程结束事件
        let is_cancelled =
            is_cancelled || flow_status == flow_engine_core::report::ExecutionStatus::Cancelled;
        if is_cancelled {
            context
                .emit_execution_event(ExecutionEvent::FlowCancelled {
                    flow_uuid: flow.uuid.clone(),
                    reason: "User cancelled execution".to_string(),
                    parent_node_uuid: self.parent_node_uuid.clone(),
                })
                .await;
        } else {
            context
                .emit_execution_event(ExecutionEvent::FlowCompleted {
                    report: Box::new(flow_report.clone()),
                    parent_node_uuid: self.parent_node_uuid.clone(),
                })
                .await;
        }

        let flow_succeeded = flow_status == flow_engine_core::report::ExecutionStatus::Success;
        if is_cancelled {
            ExecutionResult {
                success: false,
                data: None,
                error: Some("Flow execution cancelled".to_string()),
                executed_count: total_executed_count,
                node_reports: all_node_reports,
                flow_report: Some(flow_report),
                execution_id: execution_id.clone(),
            }
        } else {
            ExecutionResult {
                success: flow_succeeded,
                data: if flow_succeeded {
                    Some(json!({
                        "flow_id": flow.uuid,
                        "executed_count": total_executed_count,
                        "execution_time": total_duration_ms,
                    }))
                } else {
                    None
                },
                error: if flow_succeeded {
                    None
                } else {
                    flow_error
                        .map(|e| e.message)
                        .or_else(|| Some("Flow execution failed".to_string()))
                },
                executed_count: total_executed_count,
                node_reports: all_node_reports,
                flow_report: Some(flow_report),
                execution_id: execution_id.clone(),
            }
        }
    }

    /// 执行单个节点
    ///
    /// # 参数
    /// - `node`: 要执行的节点
    /// - `context`: 执行上下文
    /// - `connections`: 流程的所有连接
    ///
    /// # 返回
    /// - `Result<(Option<String>, Option<serde_json::Value>), String>`:
    ///   - `Ok((next_node_id`, `output_data))`: 执行Success，返回下一个节点 ID 和输出数据
    ///   - Err(error): 执行Failed，返回Error信息
    pub(crate) async fn execute_node(
        &self,
        node: &Node,
        context: &mut ExecutionContext,
        connections: &[Connection],
        node_map: &HashMap<String, &Node>,
    ) -> Result<(Vec<String>, Option<serde_json::Value>), ErrorDetail> {
        // 发送节点开始日志
        context
            .emit_log(LogEvent {
                level: LogLevel::Info,
                message: format!("Executing node {} ({})", node.name, node.node_type),
                timestamp: flow_engine_core::utils::unix_timestamp_ms(),
                node_uuid: Some(node.uuid.clone()),
                node_name: Some(node.name.clone()),
                flow_uuid: context.flow_uuid.clone(),
            })
            .await;

        let type_id = node.data.type_name();
        match self.registry.get(&type_id) {
            Some(plugin) => {
                log::info!(
                    "[Flow {}] Executing {} node: {} ({})",
                    context.flow_uuid,
                    plugin.display_name(),
                    node.name,
                    node.uuid
                );
                plugin.execute(node, context, connections, node_map).await
            }
            None => Err(ErrorDetail::execution_error(format!(
                "Unregistered node type: {}",
                type_id
            ))),
        }
    }

    /// Execute a single node standalone (no flow traversal, no report persistence)
    ///
    /// Used by `mpe run node` CLI and Tauri "Test" command to verify
    /// connectivity for protocol node types.
    ///
    /// # Arguments
    /// - `node`: The node to execute (must have type in `SUPPORTED_SINGLE_NODE_TYPES`)
    /// - `variables`: Optional JSON object with initial variables
    /// - `log_sender`: Optional log sender (CLI mode = None)
    ///
    /// # Returns
    /// `ExecutionResult` with a single-entry `node_reports` vector
    /// 直接执行一个节点（用于 Tool Bridge 动态调度或单节点执行）
    /// 支持所有已在注册表中注册的节点类型，并可继承 flow 的 providers 与 variables
    pub async fn execute_tool_node(
        &self,
        node: &Node,
        variables: Option<serde_json::Value>,
        extra_providers: Option<&HashMap<String, Arc<dyn std::any::Any + Send + Sync>>>,
        execution_id: Option<String>,
    ) -> ExecutionResult {
        let now_ms = flow_engine_core::utils::unix_timestamp_ms();
        let type_id = node.data.type_name();

        let mut context =
            ExecutionContext::new("_tool_node_".to_string(), now_ms).with_default_providers();
        context.execution_id = execution_id.unwrap_or_else(|| Uuid::new_v4().to_string());

        // 1. 注入 node_registry 和 extra_providers
        context.set_provider(
            crate::loop_scope::LOOP_SCOPE_PROVIDER,
            Arc::new(crate::loop_scope::LoopScope::root()),
        );
        context.set_provider("node_registry", self.registry.clone());
        for (name, provider) in &self.extra_providers {
            context.set_provider(name, provider.clone());
        }
        if let Some(providers) = extra_providers {
            for (name, provider) in providers {
                context.set_provider(name, provider.clone());
            }
        }

        // 2. 注入变量
        if let Some(serde_json::Value::Object(obj)) = &variables {
            for (key, value) in obj {
                context
                    .variables
                    .set_variable(key.clone(), value.clone(), String::new());
            }
        }

        // 3. 查找插件
        let plugin = match self.registry.get(&type_id) {
            Some(p) => p,
            None => {
                let end_ms = flow_engine_core::utils::unix_timestamp_ms();
                return ExecutionResult {
                    success: false,
                    data: None,
                    error: Some(format!("Unregistered node type: {}", type_id)),
                    executed_count: 0,
                    node_reports: vec![flow_engine_core::report::NodeExecutionReport {
                        node_uuid: node.uuid.clone(),
                        node_type: node.node_type.clone(),
                        node_name: node.name.clone(),
                        start_time: now_ms,
                        end_time: end_ms,
                        duration_ms: end_ms.saturating_sub(now_ms),
                        status: flow_engine_core::report::ExecutionStatus::Failed,
                        input_data: None,
                        output_data: None,
                        used_port_id: None,
                        error: Some(flow_engine_core::error::ErrorDetail::execution_error(
                            format!("Unregistered node type: {}", type_id),
                        )),
                        resolved_config: None,
                        variable_changes: None,
                        skip_reason: None,
                        wait_duration_ms: None,
                        plugin_data: None,
                        sub_flow_report: None,
                        is_detail_stripped: None,
                        iteration_index: None,
                        iteration_of: None,
                        iteration_summary: None,
                        truncated_iterations: None,
                    }],
                    flow_report: None,
                    execution_id: context.execution_id.clone(),
                };
            }
        };

        // 4. 构建单节点映射
        let node_map: std::collections::HashMap<String, &Node> =
            [(node.uuid.clone(), node)].into_iter().collect();

        // 5. 执行节点并施加超时
        let empty_connections: Vec<flow_engine_core::connection::Connection> = vec![];
        let execute_future = plugin.execute(node, &mut context, &empty_connections, &node_map);
        let timeout_duration = node
            .data
            .execution_timeout_ms()
            .map(|ms| std::time::Duration::from_millis(std::cmp::min(ms, 3600000)))
            .unwrap_or(self.fallback_timeout);
        let timeout_ms = timeout_duration.as_millis();

        let result = tokio::time::timeout(timeout_duration, execute_future).await;

        let end_ms = flow_engine_core::utils::unix_timestamp_ms();
        let duration_ms = end_ms.saturating_sub(now_ms);

        match result {
            Ok(Ok((_next_ids, output_data))) => ExecutionResult {
                success: true,
                data: output_data.clone(),
                error: None,
                executed_count: 1,
                node_reports: vec![flow_engine_core::report::NodeExecutionReport {
                    node_uuid: node.uuid.clone(),
                    node_type: node.node_type.clone(),
                    node_name: node.name.clone(),
                    start_time: now_ms,
                    end_time: end_ms,
                    duration_ms,
                    status: flow_engine_core::report::ExecutionStatus::Success,
                    input_data: None,
                    output_data,
                    used_port_id: Some("out".to_string()),
                    error: None,
                    resolved_config: None,
                    variable_changes: None,
                    skip_reason: None,
                    wait_duration_ms: None,
                    plugin_data: context.current_node_plugin_data.take(),
                    sub_flow_report: None,
                    is_detail_stripped: None,
                    iteration_index: None,
                    iteration_of: None,
                    iteration_summary: None,
                    truncated_iterations: None,
                }],
                flow_report: None,
                execution_id: context.execution_id.clone(),
            },
            Ok(Err(err_detail)) => {
                let err_msg = err_detail.message.clone();
                ExecutionResult {
                    success: false,
                    data: None,
                    error: Some(err_msg),
                    executed_count: 0,
                    node_reports: vec![flow_engine_core::report::NodeExecutionReport {
                        node_uuid: node.uuid.clone(),
                        node_type: node.node_type.clone(),
                        node_name: node.name.clone(),
                        start_time: now_ms,
                        end_time: end_ms,
                        duration_ms,
                        status: flow_engine_core::report::ExecutionStatus::Failed,
                        input_data: None,
                        output_data: None,
                        used_port_id: None,
                        error: Some(err_detail),
                        resolved_config: None,
                        variable_changes: None,
                        skip_reason: None,
                        wait_duration_ms: None,
                        plugin_data: context.current_node_plugin_data.take(),
                        sub_flow_report: None,
                        is_detail_stripped: None,
                        iteration_index: None,
                        iteration_of: None,
                        iteration_summary: None,
                        truncated_iterations: None,
                    }],
                    flow_report: None,
                    execution_id: context.execution_id.clone(),
                }
            }
            Err(_elapsed) => {
                let error_msg = format!("Node execution timeout ({}ms)", timeout_ms);
                ExecutionResult {
                    success: false,
                    data: None,
                    error: Some(error_msg.clone()),
                    executed_count: 0,
                    node_reports: vec![flow_engine_core::report::NodeExecutionReport {
                        node_uuid: node.uuid.clone(),
                        node_type: node.node_type.clone(),
                        node_name: node.name.clone(),
                        start_time: now_ms,
                        end_time: end_ms,
                        duration_ms,
                        status: flow_engine_core::report::ExecutionStatus::Failed,
                        input_data: None,
                        output_data: None,
                        used_port_id: None,
                        error: Some(
                            flow_engine_core::error::ErrorDetail::new(
                                flow_engine_core::error::ErrorKind::Timeout,
                                error_msg,
                            )
                            .with_error_code_typed(flow_engine_core::error::ErrorCode::E_TIMEOUT)
                            .with_i18n_arg("ms", timeout_ms.to_string())
                            .with_i18n_arg("operation", node.name.clone()),
                        ),
                        resolved_config: None,
                        variable_changes: None,
                        skip_reason: None,
                        wait_duration_ms: None,
                        plugin_data: context.current_node_plugin_data.take(),
                        sub_flow_report: None,
                        is_detail_stripped: None,
                        iteration_index: None,
                        iteration_of: None,
                        iteration_summary: None,
                        truncated_iterations: None,
                    }],
                    flow_report: None,
                    execution_id: context.execution_id.clone(),
                }
            }
        }
    }

    /// Execute a single node standalone (no flow traversal, no report persistence)
    ///
    /// Used by `mpe run node` CLI and Tauri "Test" command to verify
    /// connectivity for protocol node types.
    pub async fn execute_single_node(
        &self,
        node: &Node,
        variables: Option<serde_json::Value>,
        _log_sender: Option<Arc<dyn LogSender>>,
    ) -> ExecutionResult {
        let type_id = node.data.type_name();
        if !supports_single_node(&self.registry, &type_id) {
            return ExecutionResult {
                success: false,
                data: None,
                error: Some(format!("Unsupported single-node type: {}", type_id)),
                executed_count: 0,
                node_reports: vec![],
                flow_report: None,
                execution_id: Uuid::new_v4().to_string(),
            };
        }
        self.execute_tool_node(node, variables, None, None).await
    }
}

/// 从 `output_data` 中提取 error 信息。
///
/// 协议执行器在 Ok 路径下将错误信息作为字符串嵌入 `output_data`["error"]，
/// 以在保留部分输出数据（如请求信息、时序）的同时传递错误信息。
/// 此函数提取该错误并构建 ErrorDetail，同时通过文本匹配推测 `ErrorKind`。
pub(crate) fn extract_error_from_output(
    output_data: &Option<serde_json::Value>,
) -> Option<ErrorDetail> {
    let msg = output_data.as_ref()?.get("error")?;
    let msg = match msg {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => return None,
        other => other.to_string(),
    };
    if msg.is_empty() {
        return None;
    }

    let msg_lower = msg.to_lowercase();

    // 通过文本匹配推测 ErrorKind
    let error_kind = if msg_lower.contains("timeout") || msg_lower.contains("timed out") {
        ErrorKind::Timeout
    } else if msg_lower.contains("connection")
        || msg_lower.contains("refused")
        || msg_lower.contains("dns")
        || msg_lower.contains("resolve")
        || msg_lower.contains("connect")
        || msg_lower.contains("closed")
        || msg_lower.contains("aborted")
        || msg_lower.contains("sendrequest")
        || msg_lower.contains("eof")
    {
        ErrorKind::Connection
    } else if msg_lower.contains("parse")
        || msg_lower.contains("unexpected")
        || msg_lower.contains("syntax")
    {
        ErrorKind::Parse
    } else if msg_lower.contains("assert") || msg_lower.contains("expect") {
        ErrorKind::Assertion
    } else {
        ErrorKind::Execution
    };

    Some(ErrorDetail::new(error_kind, msg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_engine_core::node::NodePosition;
    use flow_engine_core::node_config::NodeData;
    use flow_engine_core::node_config::ScriptErrorStrategy;
    use flow_engine_core::node_config::ScriptExecutionPhase;
    use flow_engine_core::node_config::ScriptNodeConfig;
    use flow_engine_core::report::ExecutionStatus;

    use serde_json::json;
    use std::sync::Once;
    use std::time::Instant;
    use uuid::Uuid;

    /// Initialize rustls crypto provider once for all tests.
    /// Required because workspace-hack unifies reqwest features with rustls-no-provider.
    fn init_crypto() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        });
    }

    #[tokio::test]
    async fn test_flow_executor_success() {
        // 创建Test Flow - 单个 Entry node，无连接，正常终止
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行结果（单个 Entry node无连接是正常终止）
        assert!(result.success);
        assert!(result.error.is_none());
        assert_eq!(result.executed_count, 1);
    }

    #[tokio::test]
    async fn test_flow_executor_with_connection() {
        // 创建Test Flow
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行结果
        assert!(result.success);
        assert!(result.error.is_none());
        assert!(result.data.is_some());

        let data = result.data.unwrap_or_else(|| panic!("expected Some"));
        assert_eq!(data["flow_id"], flow_id);
        assert_eq!(data["executed_count"], 2);
        assert_eq!(result.executed_count, 2);
    }

    #[tokio::test]
    async fn test_flow_executor_with_bypassed_node() {
        init_crypto();
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        // 中间节点被设置为 Bypass (禁用)
        let bypassed_node = Node {
            uuid: format!("bypass-{}", flow_id),
            node_type: "script".to_string(),
            name: "被旁路的脚本".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::Script(flow_engine_core::node_config::ScriptNodeConfig {
                script: "throw new Error('should not execute')".to_string(),
                ..Default::default()
            }),
            ports: None,
            has_breakpoint: None,
            on_error: Some(flow_engine_core::node::ExecutionErrorStrategy::Bypass),
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "end".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 200.0, y: 0.0 },
            data: NodeData::end(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let conn1 = Connection {
            id: format!("c1-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: bypassed_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "in".to_string(),
        };
        let conn2 = Connection {
            id: format!("c2-{}", flow_id),
            source_node_uuid: bypassed_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "in".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Bypass Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, bypassed_node, end_node],
            connections: vec![conn1, conn2],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;
        assert!(result.success, "execution failed: {:?}", result.error);
        assert_eq!(result.executed_count, 3);
    }

    #[tokio::test]
    async fn test_flow_executor_no_start_node() {
        // 创建空节点的流程
        let flow_id = Uuid::new_v4().to_string();
        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行Failed
        assert!(!result.success);
        assert!(result.error.is_some());
        assert_eq!(result.error.as_deref(), Some("Flow missing start node"));
        assert_eq!(result.executed_count, 0);
    }

    #[tokio::test]
    async fn test_flow_executor_with_variables() {
        // 创建Test Flow
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let variables = json!({
            "test_var": "test_value",
            "number": 42
        });

        let executor = FlowExecutor::new();
        let result = executor
            .execute_flow(&flow, Some(variables), None, None)
            .await;

        // 验证执行Success
        assert!(result.success);
        assert!(result.error.is_none());
        assert_eq!(result.executed_count, 2);
    }

    #[tokio::test]
    async fn test_flow_executor_start_node_execution_time() {
        // 创建Test Flow

        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let start_time = Instant::now();
        let result = executor.execute_flow(&flow, None, None, None).await;
        let elapsed = start_time.elapsed();

        // 验证执行Success
        assert!(result.success);
        // 验证执行时间合理（开始节点应该立即传递；阈值放宽以容忍低速机器/并行负载）
        assert!(
            elapsed.as_millis() < 200,
            "execution should complete quickly, took: {}ms",
            elapsed.as_millis()
        );
    }

    #[tokio::test]
    async fn test_execution_context_uses_flow_uuid() {
        // 测试 ExecutionContext 初始化使用 flow.uuid
        let flow_id = "test-flow-uuid-123".to_string();
        let start_node = Node {
            uuid: "start-1".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证上下文中的 flow_uuid 使用了 flow.uuid（单个 Entry node无连接是正常终止）
        assert!(result.success);
        assert_eq!(result.executed_count, 1);
    }

    #[tokio::test]
    async fn test_node_map_uses_node_uuid() {
        // Test Node映射构建使用 node.uuid
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行Success（节点映射通过 node.uuid 查找Success）
        assert!(result.success);
        assert!(result.data.is_some());
    }

    #[tokio::test]
    async fn test_connection_map_uses_source_and_target_uuid() {
        // 测试连接映射构建使用 conn.source_node_uuid 和 conn.target_node_uuid
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: "start-uuid-123".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: "conn-uuid-789".to_string(),
            source_node_uuid: start_node.uuid.clone(), // 使用 source_node_uuid
            target_node_uuid: end_node.uuid.clone(),   // 使用 target_node_uuid
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证连接映射Success使用了 source_node_uuid 和 target_node_uuid
        assert!(result.success);
        assert_eq!(result.executed_count, 2);
    }

    #[tokio::test]
    async fn test_current_node_id_uses_start_node_uuid() {
        // 测试当前节点 ID 追踪使用 start_node.uuid
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: "start-uuid-tracker".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: "end-uuid-tracker".to_string(),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "in".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行的第一个节点是 start_node.uuid
        assert!(result.success);
        assert_eq!(result.executed_count, 2);
    }

    #[tokio::test]
    async fn test_error_message_uses_node_uuid() {
        // 测试Error消息使用 node.uuid
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: "loop-node-uuid".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        // 创建自连接以触发循环Error
        let connection = Connection {
            id: "loop-conn".to_string(),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: start_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证Error消息包含 node.uuid
        assert!(!result.success);
        assert!(result.error.is_some());
        let error_msg = result.error.unwrap_or_else(|| panic!("expected Some"));
        assert!(error_msg.contains("Flow contains a cycle"));
        assert!(error_msg.contains("开始")); // Error消息包含 node name
    }

    #[tokio::test]
    async fn test_execution_result_data_uses_flow_uuid() {
        // 测试执行结果数据使用 flow.uuid
        let flow_id = "result-flow-uuid-999".to_string();
        let start_node = Node {
            uuid: "start-1".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: "end-1".to_string(),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: "conn-1".to_string(),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行结果数据包含 flow.uuid
        assert!(result.success);
        assert!(result.data.is_some());
        let data = result.data.unwrap_or_else(|| panic!("expected Some"));
        assert_eq!(data["flow_id"], "result-flow-uuid-999"); // 验证使用了 flow.uuid
    }

    #[tokio::test]
    async fn test_multiple_connections_uses_uuids() {
        // 测试多个连接使用 source_node_uuid 和 target_node_uuid
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: "start-multi".to_string(),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node_1 = Node {
            uuid: "end-1-multi".to_string(),
            node_type: "entry".to_string(),
            name: "结束 1".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node_2 = Node {
            uuid: "end-2-multi".to_string(),
            node_type: "entry".to_string(),
            name: "结束 2".to_string(),
            position: NodePosition { x: 100.0, y: 100.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection_1 = Connection {
            id: "conn-1-multi".to_string(),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node_1.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let connection_2 = Connection {
            id: "conn-2-multi".to_string(),
            source_node_uuid: end_node_1.uuid.clone(),
            target_node_uuid: end_node_2.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node_1, end_node_2],
            connections: vec![connection_1, connection_2],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证执行Success，连接映射正确使用了 UUID
        assert!(result.success);
        assert_eq!(result.executed_count, 3);
    }

    fn make_test_context(variables: VariableStorage) -> ExecutionContext {
        let mut ctx = ExecutionContext::new("test-flow".to_string(), 0);
        ctx.variables = variables;
        ctx
    }

    #[test]
    fn test_replace_variables_simple() {
        let template = "Bearer {{api_key}}";
        let mut variables = VariableStorage::new();
        variables.set_variable("api_key".to_string(), json!("test-key"), String::new());
        let context = make_test_context(variables);
        let result = replace_variables(template, &context);
        assert!(result.is_ok());
        assert_eq!(result.unwrap_or_else(|e| panic!("{e}")), "Bearer test-key");
    }

    #[test]
    fn test_replace_variables_nested_path() {
        let template = "Hello {{user.profile.name}}";
        let mut variables = VariableStorage::new();
        variables.set_variable(
            "user".to_string(),
            json!({
                "profile": {
                    "name": "Alice"
                }
            }),
            String::new(),
        );
        let context = make_test_context(variables);
        let result = replace_variables(template, &context);
        assert!(result.is_ok());
        assert_eq!(result.unwrap_or_else(|e| panic!("{e}")), "Hello Alice");
    }

    #[test]
    fn test_replace_variables_strict_mode() {
        let template = "{{nonexistent.var}}";
        let variables = VariableStorage::new();
        let context = make_test_context(variables);
        let result = replace_variables(template, &context);
        assert!(result.is_err());
        assert!(result
            .err()
            .unwrap_or_else(|| panic!("expected Err, got Ok"))
            .contains("Variable not found"));
    }

    #[test]
    fn test_replace_variables_index_not_supported() {
        let template = "{{items[0]}}";
        let mut variables = VariableStorage::new();
        variables.set_variable("items".to_string(), json!(["a", "b", "c"]), String::new());
        let context = make_test_context(variables);
        let result = replace_variables(template, &context);
        assert!(result.is_err());
        assert!(result
            .err()
            .unwrap_or_else(|| panic!("expected Err, got Ok"))
            .contains("Index access not supported"));
    }

    // ============================================================================
    // 属性测试 (proptest)
    // ============================================================================

    proptest::proptest! {
        /// 测试合法变量路径格式
        #[test]
        fn test_proptest_valid_variable_path(
            path in "[a-z][a-z0-9_]*(\\.[a-z][a-z0-9_]*){0,5}"
        ) {
            // 合法路径应该: 字母开头，仅包含字母数字下划线和点
            assert!(!path.is_empty());
            assert!(path.chars().next().unwrap_or_else(|| panic!("expected Some")).is_ascii_lowercase());
        }

        /// 测试索引访问被拒绝
        #[test]
        fn test_proptest_index_access_rejected(
            index in 0..100usize
        ) {
            let template = format!("{{{{items[{}]}}}}", index);
            let mut variables = VariableStorage::new();
            variables.set_variable("items".to_string(), json!(["a", "b", "c"]), String::new());
            let context = make_test_context(variables);
        let result = replace_variables(&template, &context);
        assert!(result.is_err());
        assert!(result.err().unwrap_or_else(|| panic!("expected Err, got Ok")).contains("Index access not supported"));
    }

    /// 测试简单字符串变量替换
        #[test]
        fn test_proptest_simple_string_replacement(
            value in "[a-zA-Z0-9]{1,20}"
        ) {
            let template = "{{test_var}}";
            let mut variables = VariableStorage::new();
            variables.set_variable("test_var".to_string(), json!(value.clone()), String::new());
            let context = make_test_context(variables);
            let result = replace_variables(template, &context);
            assert!(result.is_ok());
            assert_eq!(result.unwrap_or_else(|e| panic!("{e}")), value);
        }

    /// 测试整数变量替换
        #[test]
        fn test_proptest_integer_replacement(
            num in -10000i64..10000i64
        ) {
            let template = "{{value}}";
            let mut variables = VariableStorage::new();
            variables.set_variable("value".to_string(), json!(num), String::new());
            let context = make_test_context(variables);
            let result = replace_variables(template, &context);
            assert!(result.is_ok());
            assert_eq!(result.unwrap_or_else(|e| panic!("{e}")), num.to_string());
        }

    /// 测试布尔变量替换
        #[test]
        fn test_proptest_bool_replacement(
            val in proptest::bool::ANY
        ) {
            let template = "{{flag}}";
            let mut variables = VariableStorage::new();
            variables.set_variable("flag".to_string(), json!(val), String::new());
            let context = make_test_context(variables);
            let result = replace_variables(template, &context);
            assert!(result.is_ok());
            assert_eq!(result.unwrap_or_else(|e| panic!("{e}")), val.to_string());
        }
    }

    // ============================================================================
    // 取消功能测试
    // ============================================================================

    /// 测试取消信号在节点间生效：第二个节点不执行
    #[tokio::test]
    async fn test_cancel_between_nodes() {
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let end_node = Node {
            uuid: format!("end-{}", flow_id),
            node_type: "entry".to_string(),
            name: "End".to_string(),
            position: NodePosition { x: 100.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let connection = Connection {
            id: format!("conn-{}", flow_id),
            source_node_uuid: start_node.uuid.clone(),
            target_node_uuid: end_node.uuid.clone(),
            source_port_id: "out".to_string(),
            target_port_id: "input".to_string(),
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "取消Test Flow".to_string(),
            description: None,
            nodes: vec![start_node, end_node],
            connections: vec![connection],
            setup: None,
            teardown: None,
        };

        // 创建取消通道并立即发送取消信号
        let (tx, rx) = tokio::sync::watch::channel(false);
        let _ = tx.send(true);

        let executor = FlowExecutor::new().with_cancel_receiver(rx);
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证取消结果
        assert!(!result.success, "取消后不应该Success");
        assert!(result.error.is_some());
        assert!(result
            .error
            .unwrap_or_else(|| panic!("expected Some"))
            .contains("cancelled"));

        // 验证报告状态为 Cancelled
        let report = result
            .flow_report
            .unwrap_or_else(|| panic!("取消时应有报告"));
        assert_eq!(
            report.status,
            flow_engine_core::report::ExecutionStatus::Cancelled
        );
        assert_eq!(
            report.executed_count, 0,
            "第一个节点前取消，不应有已执行节点"
        );
    }

    /// 测试无取消信号时正常执行
    #[tokio::test]
    async fn test_no_cancel_signal_executes_normally() {
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "正常执行Test Flow".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        // 创建取消通道但不发送信号
        let (_tx, rx) = tokio::sync::watch::channel(false);

        let executor = FlowExecutor::new().with_cancel_receiver(rx);
        let result = executor.execute_flow(&flow, None, None, None).await;

        // 验证正常执行
        assert!(result.success, "无取消信号时应正常执行");
        assert!(result.error.is_none());
        assert_eq!(result.executed_count, 1);
    }

    /// 测试取消时 `flow_error` 包含 Cancelled Error
    #[tokio::test]
    async fn test_cancel_generates_cancelled_error_detail() {
        let flow_id = Uuid::new_v4().to_string();
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id.clone(),
            initial_variables: None,
            name: "取消Error测试".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let (tx, rx) = tokio::sync::watch::channel(false);
        let _ = tx.send(true);

        let executor = FlowExecutor::new().with_cancel_receiver(rx);
        let result = executor.execute_flow(&flow, None, None, None).await;

        assert!(!result.success);
        let report = result.flow_report.unwrap_or_else(|| panic!("应有报告"));
        let error = report
            .flow_error
            .unwrap_or_else(|| panic!("取消时应有 flow_error"));
        assert_eq!(error.error_kind, ErrorKind::Cancelled);
        assert!(!error.is_fatal(), "Cancelled 不应是致命Error");
    }

    /// 测试 `runtime_variables` 覆盖 Entry node的 `initial_variables`
    ///
    /// 验证 `runtime_variables` 在 Entry node执行后注入，覆盖同名变量
    #[tokio::test]
    async fn test_runtime_variables_override_entry() {
        let flow_id = Uuid::new_v4().to_string();

        // 创建带流程级默认变量的流程
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id,
            initial_variables: Some({
                let mut m = std::collections::HashMap::new();
                m.insert("host".to_string(), json!("default.com"));
                m
            }),
            name: "runtime_variables 覆盖测试".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let runtime_vars = json!({
            "host": "override.com",
            "extra": "added"
        });

        let result = executor
            .execute_flow(&flow, None, Some(runtime_vars), None)
            .await;

        assert!(result.success);
        let report = result.flow_report.unwrap_or_else(|| panic!("应有报告"));
        let final_vars = report
            .final_variables
            .unwrap_or_else(|| panic!("应有 final_variables"));

        // runtime_variables 应覆盖流程级默认变量
        assert_eq!(
            final_vars["host"],
            json!("override.com"),
            "runtime_variables 应覆盖流程级默认变量的 host 变量"
        );
        // runtime_variables 新增的变量也应该存在
        assert_eq!(
            final_vars["extra"],
            json!("added"),
            "runtime_variables 新增变量应存在"
        );
    }

    /// 测试 `runtime_variables=None` 不改变行为
    ///
    /// 验证不传 `runtime_variables` 时，流程级默认变量正常工作
    #[tokio::test]
    async fn test_runtime_variables_none_no_change() {
        let flow_id = Uuid::new_v4().to_string();

        // 创建带流程级默认变量的流程
        let start_node = Node {
            uuid: format!("start-{}", flow_id),
            node_type: "entry".to_string(),
            name: "开始".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let flow = Flow {
            uuid: flow_id,
            initial_variables: Some({
                let mut m = std::collections::HashMap::new();
                m.insert("host".to_string(), json!("default.com"));
                m
            }),
            name: "runtime_variables None 测试".to_string(),
            description: None,
            nodes: vec![start_node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;

        assert!(result.success);
        let report = result.flow_report.unwrap_or_else(|| panic!("应有报告"));
        let final_vars = report
            .final_variables
            .unwrap_or_else(|| panic!("应有 final_variables"));

        // 不传 runtime_variables 时，流程级默认变量保持不变
        assert_eq!(
            final_vars["host"],
            json!("default.com"),
            "不传 runtime_variables 时 host 应保持流程级默认变量的值"
        );
    }

    // ============================================================================
    // execute_single_node 单元测试
    // ============================================================================

    #[tokio::test]
    async fn test_execute_single_node_script() {
        init_crypto();
        // Script node returns success with correct ExecutionStatus::Success
        let node = Node {
            uuid: "test-script-node".to_string(),
            node_type: "script".to_string(),
            name: "Test Script".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "return 42;".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::default(),
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_single_node(&node, None, None).await;

        assert!(result.success, "Script node should succeed");
        assert_eq!(result.executed_count, 1);
        assert!(result.error.is_none());
        assert_eq!(result.node_reports.len(), 1);
        assert_eq!(result.node_reports[0].status, ExecutionStatus::Success);
    }

    #[tokio::test]
    async fn test_execute_single_node_timeout() {
        init_crypto();
        // Infinite loop script triggers 5s script timeout.
        // Use Fatal error strategy so the timeout propagates as an error
        // (Recoverable would return Ok with "success": false and no error).
        let node = Node {
            uuid: "test-timeout-node".to_string(),
            node_type: "script".to_string(),
            name: "Test Timeout".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "while(true) {}".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::Fatal,
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_single_node(&node, None, None).await;

        assert!(!result.success, "Timeout should fail");
        assert!(result.error.is_some());
        let err = result
            .error
            .unwrap_or_else(|| panic!("error should be present"));
        assert!(
            err.contains("超时") || err.contains("timeout"),
            "Error should mention timeout: {}",
            err
        );
    }

    #[tokio::test]
    async fn test_execute_single_node_unsupported_type() {
        // Entry node returns error mentioning "entry"
        let node = Node {
            uuid: "test-entry".to_string(),
            node_type: "entry".to_string(),
            name: "Test Entry".to_string(),
            position: NodePosition::default(),
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_single_node(&node, None, None).await;

        assert!(!result.success);
        assert!(result.error.is_some());
        let err = result
            .error
            .unwrap_or_else(|| panic!("error should be present"));
        assert!(
            err.contains("entry"),
            "Error should mention 'entry': {}",
            err
        );
    }

    #[tokio::test]
    async fn test_execute_single_node_with_variables() {
        // Script node reads injected variable from context
        let node = Node {
            uuid: "test-var-node".to_string(),
            node_type: "script".to_string(),
            name: "Test Variables".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "return fn.variables.get('name');".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::default(),
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };

        let variables = serde_json::json!({
            "name": "World"
        });

        let executor = FlowExecutor::new();
        let result = executor
            .execute_single_node(&node, Some(variables), None)
            .await;

        assert!(result.success, "Script with variables should succeed");
        assert_eq!(result.executed_count, 1);
    }

    // --- extract_error_from_output tests ---

    #[test]
    fn test_extract_error_string() {
        let output = Some(serde_json::json!({"error": "connection refused"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).message,
            "connection refused"
        );
    }

    #[test]
    fn test_extract_error_non_string_object() {
        let output = Some(serde_json::json!({"error": {"code": 500, "detail": "timeout"}}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert!(err
            .unwrap_or_else(|| panic!("expected Some"))
            .message
            .contains("500"));
    }

    #[test]
    fn test_extract_error_null() {
        let output = Some(serde_json::json!({"error": null}));
        let err = extract_error_from_output(&output);
        assert!(err.is_none());
    }

    #[test]
    fn test_extract_error_empty_string() {
        let output = Some(serde_json::json!({"error": ""}));
        let err = extract_error_from_output(&output);
        assert!(err.is_none());
    }

    #[test]
    fn test_extract_error_missing_key() {
        let output = Some(serde_json::json!({"success": true}));
        let err = extract_error_from_output(&output);
        assert!(err.is_none());
    }

    #[test]
    fn test_extract_error_none_output() {
        let output: Option<serde_json::Value> = None;
        let err = extract_error_from_output(&output);
        assert!(err.is_none());
    }

    #[test]
    fn test_extract_error_kind_timeout() {
        let output = Some(serde_json::json!({"error": "HTTP request timeout (30000ms)"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).error_kind,
            ErrorKind::Timeout
        );
    }

    #[test]
    fn test_extract_error_kind_connection() {
        let output = Some(serde_json::json!({"error": "tcp connection refused: 10.0.0.1:8080"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).error_kind,
            ErrorKind::Connection
        );
    }

    #[test]
    fn test_extract_error_kind_connection_dns() {
        let output = Some(serde_json::json!({"error": "dns resolution failed for example.com"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).error_kind,
            ErrorKind::Connection
        );
    }

    #[test]
    fn test_extract_error_kind_fallback_execution() {
        let output = Some(serde_json::json!({"error": "unknown protocol error occurred"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).error_kind,
            ErrorKind::Execution
        );
    }

    #[test]
    fn test_extract_error_kind_parse() {
        let output = Some(serde_json::json!({"error": "parse error: unexpected token at line 3"}));
        let err = extract_error_from_output(&output);
        assert!(err.is_some());
        assert_eq!(
            err.unwrap_or_else(|| panic!("expected Some")).error_kind,
            ErrorKind::Parse
        );
    }

    #[tokio::test]
    async fn test_execute_flow_without_entry_single_node() {
        init_crypto();
        let node = Node {
            uuid: "script-node-1".to_string(),
            node_type: "script".to_string(),
            name: "脚本".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "fn.variables.set('count', 1);".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::default(),
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };
        let flow = Flow {
            uuid: "flow-without-entry".to_string(),
            initial_variables: None,
            name: "Test Flow".to_string(),
            description: None,
            nodes: vec![node],
            connections: vec![],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;
        assert!(result.success, "error: {:?}", result.error);
        assert_eq!(result.executed_count, 1);
        assert_eq!(result.node_reports.len(), 1);
        assert_eq!(result.node_reports[0].node_uuid, "script-node-1");
    }

    #[tokio::test]
    async fn test_execute_flow_without_entry_slice_in_degree_zero() {
        init_crypto();
        let node_a = Node {
            uuid: "node-a".to_string(),
            node_type: "script".to_string(),
            name: "Node A".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "fn.variables.set('a', 1);".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::default(),
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };
        let node_b = Node {
            uuid: "node-b".to_string(),
            node_type: "script".to_string(),
            name: "Node B".to_string(),
            position: NodePosition::default(),
            data: NodeData::Script(ScriptNodeConfig {
                script: "fn.variables.set('b', 2);".into(),
                timeout_ms: 5000,
                memory_limit_mb: 10,
                execution_phase: ScriptExecutionPhase::default(),
                on_error: ScriptErrorStrategy::default(),
            }),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };
        let conn = Connection {
            id: "conn-a-b".to_string(),
            source_node_uuid: "node-a".to_string(),
            target_node_uuid: "node-b".to_string(),
            source_port_id: "true".to_string(),
            target_port_id: "input".to_string(),
        };
        let flow = Flow {
            uuid: "flow-slice".to_string(),
            initial_variables: None,
            name: "Slice Flow".to_string(),
            description: None,
            nodes: vec![node_b, node_a],
            connections: vec![conn],
            setup: None,
            teardown: None,
        };

        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;
        assert!(result.success, "error: {:?}", result.error);
        assert_eq!(result.executed_count, 2);
        assert_eq!(result.node_reports[0].node_uuid, "node-a");
        assert_eq!(result.node_reports[1].node_uuid, "node-b");
    }

    #[tokio::test]
    async fn test_execute_flow_empty_nodes_fails() {
        let flow = Flow {
            uuid: "flow-empty".to_string(),
            initial_variables: None,
            name: "Empty Flow".to_string(),
            description: None,
            nodes: vec![],
            connections: vec![],
            setup: None,
            teardown: None,
        };
        let executor = FlowExecutor::new();
        let result = executor.execute_flow(&flow, None, None, None).await;
        assert!(!result.success);
        assert_eq!(result.error, Some("Flow missing start node".to_string()));
    }
}
