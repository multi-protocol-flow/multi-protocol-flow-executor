//! Headless host tool backend used by `mpe ai`.
//!
//! Every tool executes directly against the Rust engine (flow storage,
//! validator, executor, environment files, plugin manager, workspace tools
//! and the shell gate) without needing a GUI session.

use async_trait::async_trait;
use flow_engine_core::connection::Connection;
use flow_engine_core::error::ErrorCode;
use flow_engine_core::flow::{merge_variable_layers, EnvironmentSet, Flow};
use flow_engine_core::log_event::{LogEvent, LogLevel};
use flow_engine_core::node::{ExecutionErrorStrategy, Node, NodePosition};
use flow_engine_core::node_config::{EntryConfig, NodeData};
use flow_engine_core::registry::NodeRegistry;
use flow_engine_core::report::{ExecutionStatus, FlowExecutionReport};
use flow_engine_core::traits::LogSender;
use flow_engine_exec::ExecPolicy;
use flow_engine_executor::executor::FlowExecutor;
use flow_engine_executor::storage;
use flow_engine_executor::validator::{FlowValidator, ValidationResult};
use flow_engine_plugin::datasource::{
    BrowseParams, DataItem, GetTemplatesParams, NodeTemplate, BROWSE_METHOD, GET_TEMPLATES_METHOD,
};
use flow_engine_plugin::discovery::{PluginScan, ScanEntry, ScanSkipReason};
use flow_engine_plugin::manager::PluginManager;
use flow_engine_plugin_marketplace::{install_plugin, MarketplaceClient};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::RwLock;

/// One configured datasource connection (from `--datasource-config`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasourceConnection {
    /// Connection id.
    pub id: String,
    /// Datasource plugin id.
    pub datasource_id: String,
    /// Display name.
    #[serde(default)]
    pub name: String,
    /// Plugin-specific config forwarded verbatim.
    #[serde(default)]
    pub config: Value,
}

/// `--datasource-config` JSON file shape.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DatasourceConfigFile {
    /// Connections list.
    #[serde(default)]
    pub connections: Vec<DatasourceConnection>,
}

/// Host tool execution context.
pub struct HostToolContext {
    /// Flows directory.
    pub flows_dir: PathBuf,
    /// Environments directory.
    pub environments_dir: PathBuf,
    /// Plugins directory.
    pub plugins_dir: PathBuf,
    /// Workspace directory (linked project root).
    pub workspace_dir: Option<PathBuf>,
    /// Active flow.
    pub active_flow: RwLock<Option<Flow>>,
    /// Active flow file path (absolute after load/create).
    pub active_flow_path: RwLock<Option<PathBuf>>,
    /// Active environment name.
    pub active_environment: RwLock<Option<String>>,
    /// Shared node registry.
    pub registry: Arc<RwLock<Arc<NodeRegistry>>>,
    /// Shared plugin manager.
    pub plugin_manager: Arc<RwLock<Option<Arc<PluginManager>>>>,
    /// Local command execution policy.
    pub exec_policy: Arc<ExecPolicy>,
    /// Default marketplace URL.
    pub marketplace_url: String,
    /// Datasource connections.
    pub datasource_connections: HashMap<String, DatasourceConnection>,
    /// Last execution report.
    pub last_report: RwLock<Option<FlowExecutionReport>>,
    /// Recent ERROR console logs (max 5).
    pub recent_console_errors: Arc<RwLock<Vec<String>>>,
}

impl HostToolContext {
    /// Create a new host tool context.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        flows_dir: PathBuf,
        environments_dir: PathBuf,
        plugins_dir: PathBuf,
        workspace_dir: Option<PathBuf>,
        registry: Arc<RwLock<Arc<NodeRegistry>>>,
        plugin_manager: Arc<RwLock<Option<Arc<PluginManager>>>>,
        exec_policy: Arc<ExecPolicy>,
        marketplace_url: String,
        datasource_connections: HashMap<String, DatasourceConnection>,
    ) -> Self {
        Self {
            flows_dir,
            environments_dir,
            plugins_dir,
            workspace_dir,
            active_flow: RwLock::new(None),
            active_flow_path: RwLock::new(None),
            active_environment: RwLock::new(None),
            registry,
            plugin_manager,
            exec_policy,
            marketplace_url,
            datasource_connections,
            last_report: RwLock::new(None),
            recent_console_errors: Arc::new(RwLock::new(Vec::new())),
        }
    }

    async fn registry_arc(&self) -> Arc<NodeRegistry> {
        self.registry.read().await.clone()
    }

    async fn current_flow(&self) -> Option<Flow> {
        self.active_flow.read().await.clone()
    }

    async fn require_flow(&self) -> Result<Flow, String> {
        self.current_flow()
            .await
            .ok_or_else(|| "No active flow. Call create_flow or open_flow first.".to_string())
    }

    fn validate_flow_with(&self, flow: &Flow, registry: &NodeRegistry) -> ValidationResult {
        FlowValidator::new().validate_with_registry_and_dirs(
            flow,
            registry,
            std::slice::from_ref(&self.flows_dir),
        )
    }

    async fn persist_flow(&self, flow: &Flow) -> Result<Option<String>, String> {
        let path = { self.active_flow_path.read().await.clone() };
        if let Some(p) = path {
            let path_str = p.to_string_lossy().to_string();
            storage::save_flow(flow, &path_str)?;
            return Ok(Some(path_str));
        }
        storage::save_flow_file(flow, &self.flows_dir)?;
        let list = storage::list_flow_files(&self.flows_dir)?;
        if let Some(meta) = list.into_iter().find(|m| m.uuid == flow.uuid) {
            let path_buf = PathBuf::from(&meta.file_path);
            *self.active_flow_path.write().await = Some(path_buf);
            Ok(Some(meta.file_path))
        } else {
            Ok(None)
        }
    }

    async fn commit_flow(&self, flow: Flow) -> Result<Option<String>, String> {
        let saved = self.persist_flow(&flow).await?;
        *self.active_flow.write().await = Some(flow);
        Ok(saved)
    }

    /// Refresh the plugin manager and node registry from `plugins_dir`.
    pub async fn refresh_plugins(&self) -> Result<(), String> {
        let existing = { self.plugin_manager.read().await.clone() };
        let mut manager = PluginManager::new(self.plugins_dir.clone());
        if let Some(old) = existing {
            manager = manager
                .with_connection_config(old.connection_config().clone())
                .with_default_execution_timeout(old.default_execution_timeout())
                .with_describe_timeout(old.describe_timeout());
            if let Some(locale) = old.host_locale() {
                manager = manager.with_host_locale(Some(locale.to_string()));
            }
        }
        manager.scan_and_describe().await;
        let manager = Arc::new(manager);
        let new_registry =
            Arc::new(flow_engine_executor::default_registry::default_registry_with_plugins(&manager));
        *self.registry.write().await = new_registry;
        *self.plugin_manager.write().await = Some(manager);
        Ok(())
    }

    /// Execute one tool by name with parsed JSON arguments.
    pub async fn execute_tool(&self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            "batch_create_pipeline" => self.tool_batch_create_pipeline(&args).await,
            "add_node" => self.tool_add_node(&args).await,
            "update_node_config" => self.tool_update_node_config(&args).await,
            "connect_nodes" => self.tool_connect_nodes(&args).await,
            "disconnect_nodes" => self.tool_disconnect_nodes(&args).await,
            "auto_layout" => self.tool_auto_layout(&args).await,
            "delete_nodes" => self.tool_delete_nodes(&args).await,
            "clear_canvas" => self.tool_clear_canvas().await,
            "get_node_detail" => self.tool_get_node_detail(&args).await,
            "get_node_type_schema" => self.tool_get_node_type_schema(&args).await,
            "get_flow_nodes_config" => self.tool_get_flow_nodes_config(&args).await,
            "generate_or_update_script" => self.tool_generate_or_update_script(&args).await,
            "list_flows" => self.tool_list_flows().await,
            "create_flow" => self.tool_create_flow(&args).await,
            "open_flow" => self.tool_open_flow(&args).await,
            "save_current_flow" => self.tool_save_current_flow().await,
            "list_datasource_plugins" => self.tool_list_datasource_plugins().await,
            "browse_datasource" => self.tool_browse_datasource(&args).await,
            "import_datasource_item_to_flow" => self.tool_import_datasource_item(&args).await,
            "list_plugins" => self.tool_list_plugins().await,
            "install_marketplace_plugin" => self.tool_install_marketplace_plugin(&args).await,
            "list_environments" => self.tool_list_environments().await,
            "set_environment_variable" => self.tool_set_environment_variable(&args).await,
            "switch_active_environment" => self.tool_switch_active_environment(&args).await,
            "set_flow_variable" => self.tool_set_flow_variable(&args).await,
            "remove_flow_variable" => self.tool_remove_flow_variable(&args).await,
            "validate_flow" => self.tool_validate_flow().await,
            "run_flow" => self.tool_run_flow().await,
            "cancel_flow_execution" => Ok(json!({
                "success": true,
                "message": "No flow execution is currently running."
            })),
            "get_last_execution_report" => self.tool_get_last_execution_report().await,
            "diagnose_flow_errors" => self.tool_diagnose_flow_errors(&args).await,
            "scan_project_structure" => self.tool_scan_project_structure(&args).await,
            "search_project_code" => self.tool_search_project_code(&args).await,
            "read_source_code" => self.tool_read_source_code(&args).await,
            "inspect_api_spec" => self.tool_inspect_api_spec(&args).await,
            "run_terminal_command" => self.tool_run_terminal_command(&args).await,
            "ask_user" => Err("ask_user is handled by the agent loop, not the tool backend".into()),
            "update_theme_or_locale" => Err("update_theme_or_locale is a GUI-only tool".into()),
            other => Err(format!("Unknown AI tool: \"{}\"", other)),
        }
    }

    // ===================== Canvas / script tools =====================

    async fn tool_batch_create_pipeline(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let nodes_spec = args
            .get("nodes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if nodes_spec.is_empty() {
            return Err("Pipeline nodes array cannot be empty.".to_string());
        }
        let edges = args
            .get("edges")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let registry = self.registry_arc().await;
        let registry_ref = registry.as_ref();

        let mut id_map: HashMap<String, (String, String)> = HashMap::new();
        let mut alias_keys: Vec<String> = Vec::new();
        for existing in &flow.nodes {
            id_map.insert(existing.uuid.clone(), (existing.uuid.clone(), existing.node_type.clone()));
            alias_keys.push(existing.uuid.clone());
            id_map.insert(existing.name.clone(), (existing.uuid.clone(), existing.node_type.clone()));
            alias_keys.push(existing.name.clone());
        }

        let connect_from_node_uuid = args
            .get("connect_from_node_uuid")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let connect_from_port = args
            .get("connect_from_port")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let mut initial_predecessor_uuid: Option<String> = connect_from_node_uuid.clone();
        let mut initial_predecessor_type: Option<String> = None;
        if initial_predecessor_uuid.is_none()
            && flow.nodes.len() == 1
            && flow.nodes[0].node_type == "entry"
        {
            let entry = &flow.nodes[0];
            let has_out = flow
                .connections
                .iter()
                .any(|c| c.source_node_uuid == entry.uuid);
            if !has_out {
                initial_predecessor_uuid = Some(entry.uuid.clone());
                initial_predecessor_type = Some("entry".to_string());
            }
        } else if let Some(uuid) = &initial_predecessor_uuid {
            if let Some(found) = flow.nodes.iter().find(|n| &n.uuid == uuid) {
                initial_predecessor_type = Some(found.node_type.clone());
            }
        }

        let mut prev_uuid = initial_predecessor_uuid.clone();
        let mut prev_type = initial_predecessor_type.clone();
        let mut created_nodes: Vec<Value> = Vec::new();
        let mut created_node_refs: Vec<(String, String, String, Option<String>)> = Vec::new();
        let mut created_connections: Vec<Value> = Vec::new();

        let node_count_before = flow.nodes.len();
        let (start_x, start_y) = if let Some(last) = flow.nodes.last() {
            (last.position.x + 220.0, last.position.y)
        } else {
            (100.0, 150.0)
        };

        for (i, spec) in nodes_spec.iter().enumerate() {
            let node_type = spec
                .get("type")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Pipeline node missing required \"type\"".to_string())?
                .to_string();
            let uuid = uuid::Uuid::new_v4().to_string();
            let name = spec
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{}_{}", node_type.to_uppercase(), node_count_before + i + 1));
            let config = spec.get("config").cloned().unwrap_or_else(|| json!({}));
            let data = build_node_data(&node_type, &config, registry_ref)?;
            let on_error = spec
                .get("on_error")
                .and_then(|v| v.as_str())
                .and_then(|s| serde_json::from_value::<ExecutionErrorStrategy>(json!(s)).ok());
            let node = Node {
                uuid: uuid.clone(),
                node_type: node_type.clone(),
                name: name.clone(),
                position: NodePosition {
                    x: start_x + i as f64 * 220.0,
                    y: start_y,
                },
                data,
                ports: None,
                has_breakpoint: None,
                on_error,
            };
            flow.nodes.push(node);
            let id_alias = spec.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
            let mut created_json = Map::new();
            created_json.insert("uuid".into(), json!(uuid));
            created_json.insert("name".into(), json!(name));
            created_json.insert("type".into(), json!(node_type));
            if let Some(id) = &id_alias {
                created_json.insert("id".into(), json!(id));
            }
            created_nodes.push(Value::Object(created_json));
            created_node_refs.push((uuid.clone(), name.clone(), node_type.clone(), id_alias.clone()));

            id_map.insert(uuid.clone(), (uuid.clone(), node_type.clone()));
            alias_keys.push(uuid.clone());
            id_map.insert(name.clone(), (uuid.clone(), node_type.clone()));
            alias_keys.push(name.clone());
            id_map.insert(i.to_string(), (uuid.clone(), node_type.clone()));
            if let Some(id) = &id_alias {
                id_map.insert(id.clone(), (uuid.clone(), node_type.clone()));
            }

            if edges.is_empty() {
                if let (Some(pu), Some(pt)) = (&prev_uuid, &prev_type) {
                    let requested_source = if i == 0 {
                        connect_from_port.as_deref()
                    } else {
                        None
                    };
                    let (source_port, target_port) =
                        resolve_default_ports(pt, &node_type, requested_source, Some("in"));
                    let conn_id = format!("conn_{}_{}_to_{}_{}", pu, source_port, uuid, target_port);
                    flow.connections.push(Connection {
                        id: conn_id.clone(),
                        source_node_uuid: pu.clone(),
                        source_port_id: source_port.clone(),
                        target_node_uuid: uuid.clone(),
                        target_port_id: target_port.clone(),
                    });
                    created_connections.push(json!({
                        "id": conn_id,
                        "source": format!("{}:{}", pu, source_port),
                        "target": format!("{}:{}", uuid, target_port),
                    }));
                }
            }
            prev_uuid = Some(uuid);
            prev_type = Some(node_type);
        }

        let has_predecessor_in_edges = edges.iter().any(|e| {
            let src = e.get("source").and_then(|v| v.as_str()).unwrap_or("");
            Some(src) == initial_predecessor_uuid.as_deref()
                || src == "entry"
                || src == "Entry"
                || Some(src) == initial_predecessor_type.as_deref()
        });
        if !edges.is_empty() {
            if let (Some(iu), Some(it)) = (&initial_predecessor_uuid, &initial_predecessor_type) {
                if !has_predecessor_in_edges {
                    if let Some((fu, _, ft, _)) = created_node_refs.first() {
                        let (source_port, target_port) =
                            resolve_default_ports(it, ft, connect_from_port.as_deref(), Some("in"));
                        let conn_id =
                            format!("conn_{}_{}_to_{}_{}", iu, source_port, fu, target_port);
                        flow.connections.push(Connection {
                            id: conn_id.clone(),
                            source_node_uuid: iu.clone(),
                            source_port_id: source_port.clone(),
                            target_node_uuid: fu.clone(),
                            target_port_id: target_port.clone(),
                        });
                        created_connections.push(json!({
                            "id": conn_id,
                            "source": format!("{}:{}", iu, source_port),
                            "target": format!("{}:{}", fu, target_port),
                        }));
                    }
                }
            }
        }

        if !edges.is_empty() {
            for edge in &edges {
                let source_alias = edge.get("source").and_then(|v| v.as_str()).unwrap_or("");
                let target_alias = edge.get("target").and_then(|v| v.as_str()).unwrap_or("");
                let source_info = id_map.get(source_alias).cloned().or_else(|| {
                    flow.nodes
                        .iter()
                        .find(|n| n.uuid == source_alias || n.name == source_alias)
                        .map(|n| (n.uuid.clone(), n.node_type.clone()))
                });
                let Some((su, st)) = source_info else {
                    return Err(format!(
                        "Cannot resolve edge source \"{}\". Valid aliases or names are: {}",
                        source_alias,
                        alias_keys.join(", ")
                    ));
                };
                let target_info = id_map.get(target_alias).cloned().or_else(|| {
                    flow.nodes
                        .iter()
                        .find(|n| n.uuid == target_alias || n.name == target_alias)
                        .map(|n| (n.uuid.clone(), n.node_type.clone()))
                });
                let Some((tu, tt)) = target_info else {
                    return Err(format!(
                        "Cannot resolve edge target \"{}\". Valid aliases or names are: {}",
                        target_alias,
                        alias_keys.join(", ")
                    ));
                };
                let (source_port, target_port) = resolve_default_ports(
                    &st,
                    &tt,
                    edge.get("source_port").and_then(|v| v.as_str()),
                    edge.get("target_port").and_then(|v| v.as_str()),
                );
                let conn_id = format!("conn_{}_{}_to_{}_{}", su, source_port, tu, target_port);
                flow.connections.push(Connection {
                    id: conn_id.clone(),
                    source_node_uuid: su.clone(),
                    source_port_id: source_port.clone(),
                    target_node_uuid: tu.clone(),
                    target_port_id: target_port.clone(),
                });
                created_connections.push(json!({
                    "id": conn_id,
                    "source": format!("{}:{}", su, source_port),
                    "target": format!("{}:{}", tu, target_port),
                }));
            }
        }

        // Auto-resolve variable:extractor source_node_id.
        for (idx, (cuuid, _, ctype, _)) in created_node_refs.iter().enumerate() {
            if ctype != "variable:extractor" {
                continue;
            }
            let Some(node_idx) = flow.nodes.iter().position(|n| &n.uuid == cuuid) else {
                continue;
            };
            let data_value = serde_json::to_value(&flow.nodes[node_idx].data).unwrap_or(Value::Null);
            let raw_source = data_value
                .get("source_node_id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let mut resolved: Option<String> = None;
            if !raw_source.is_empty() {
                if let Some((mu, _)) = id_map.get(&raw_source) {
                    resolved = Some(mu.clone());
                } else if let Some(n) = flow
                    .nodes
                    .iter()
                    .find(|n| n.uuid == raw_source || n.name == raw_source)
                {
                    resolved = Some(n.uuid.clone());
                }
            }
            if resolved.is_none() {
                // BFS upstream over connections.
                let mut queue: Vec<String> = flow
                    .connections
                    .iter()
                    .filter(|c| &c.target_node_uuid == cuuid)
                    .map(|c| c.source_node_uuid.clone())
                    .collect();
                let mut visited: HashSet<String> = HashSet::new();
                visited.insert(cuuid.clone());
                while !queue.is_empty() {
                    let curr = queue.remove(0);
                    if visited.contains(&curr) {
                        continue;
                    }
                    visited.insert(curr.clone());
                    if let Some(src_node) = flow.nodes.iter().find(|n| n.uuid == curr) {
                        if is_producer_node(&src_node.node_type) {
                            resolved = Some(src_node.uuid.clone());
                            break;
                        }
                    }
                    for conn in &flow.connections {
                        if conn.target_node_uuid == curr && !visited.contains(&conn.source_node_uuid) {
                            queue.push(conn.source_node_uuid.clone());
                        }
                    }
                }
            }
            if resolved.is_none() && idx > 0 {
                for j in (0..idx).rev() {
                    let spec_type = nodes_spec[j]
                        .get("type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if is_producer_node(spec_type) {
                        resolved = Some(created_node_refs[j].0.clone());
                        break;
                    }
                }
            }
            if resolved.is_none() {
                if let Some(curr_idx) = flow.nodes.iter().position(|n| &n.uuid == cuuid) {
                    if curr_idx > 0 {
                        for j in (0..curr_idx).rev() {
                            if is_producer_node(&flow.nodes[j].node_type) {
                                resolved = Some(flow.nodes[j].uuid.clone());
                                break;
                            }
                        }
                    }
                }
            }
            if let Some(resolved) = resolved {
                if raw_source != resolved {
                    set_data_field(
                        &mut flow.nodes[node_idx].data,
                        "source_node_id",
                        json!(resolved),
                    )?;
                }
            }
        }

        apply_layered_layout(&mut flow);
        self.commit_flow(flow.clone()).await?;

        let validation = self.validate_flow_with(&flow, registry_ref);
        let validation_value = validation_to_value(&validation);
        let should_auto_run = args.get("auto_run").and_then(|v| v.as_bool()).unwrap_or(true);

        let mut execution_result: Option<Value> = None;
        if validation.valid && should_auto_run {
            match self.run_flow_internal(&flow).await {
                Ok(run_res) => {
                    let status = run_res
                        .get("status")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            Some(if run_res.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                                "success".to_string()
                            } else {
                                "failed".to_string()
                            })
                        });
                    let flow_error_str = run_res
                        .get("flow_error")
                        .and_then(|v| v.get("message"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            run_res
                                .get("error")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                        });
                    let executed_count = {
                        let report = self.last_report.read().await;
                        report.as_ref().map(|r| r.executed_count)
                    };
                    execution_result = Some(json!({
                        "status": status,
                        "duration_ms": run_res.get("execution_time_ms").cloned().unwrap_or(Value::Null),
                        "executed_count": executed_count,
                        "flow_error": flow_error_str,
                        "failed_nodes": run_res.get("failed_nodes").cloned().unwrap_or_else(|| json!([])),
                        "diagnostic_summary": run_res.get("diagnostic_summary").cloned().unwrap_or(Value::Null),
                        "error": run_res.get("error").cloned().unwrap_or(Value::Null),
                    }));
                }
                Err(err) => {
                    execution_result = Some(json!({
                        "status": "failed",
                        "flow_error": err,
                        "failed_nodes": [],
                    }));
                }
            }
        }

        let verification = if !validation.valid {
            json!({
                "status": "invalid",
                "executed": false,
                "errors": validation.errors.iter().map(|e| format!("{}: {}", error_code_str(&e.code), e.message)).collect::<Vec<_>>(),
            })
        } else if !should_auto_run {
            json!({"status": "not_run", "executed": false, "errors": []})
        } else if execution_result
            .as_ref()
            .and_then(|e| e.get("status"))
            .and_then(|s| s.as_str())
            == Some("success")
        {
            json!({"status": "passed", "executed": true, "errors": []})
        } else {
            let diagnostic = execution_result
                .as_ref()
                .and_then(|e| e.get("diagnostic_summary"))
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let flow_error = execution_result
                .as_ref()
                .and_then(|e| e.get("flow_error"))
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let err_text = diagnostic
                .or(flow_error)
                .unwrap_or_else(|| "Execution failed".to_string());
            json!({"status": "failed", "executed": true, "errors": [err_text]})
        };

        let mut result = Map::new();
        result.insert("success".into(), json!(true));
        result.insert("created_count".into(), json!(created_nodes.len()));
        result.insert("created_nodes".into(), Value::Array(created_nodes));
        result.insert("created_connections".into(), Value::Array(created_connections));
        result.insert("validation".into(), validation_value);
        result.insert("verification".into(), verification);
        if let Some(exec) = execution_result {
            result.insert("execution".into(), exec);
        }
        Ok(Value::Object(result))
    }

    async fn tool_add_node(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let node_type = args
            .get("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: type".to_string())?
            .to_string();
        let uuid = uuid::Uuid::new_v4().to_string();
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("{}_{}", node_type.to_uppercase(), flow.nodes.len() + 1));
        let position = if let Some(pos) = args.get("position").and_then(|p| p.as_object()) {
            NodePosition {
                x: pos.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0),
                y: pos.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0),
            }
        } else if let Some(last) = flow.nodes.last() {
            NodePosition {
                x: last.position.x + 220.0,
                y: last.position.y,
            }
        } else {
            NodePosition { x: 100.0, y: 150.0 }
        };
        let registry = self.registry_arc().await;
        let config = args.get("config").cloned().unwrap_or_else(|| json!({}));
        let mut data = build_node_data(&node_type, &config, registry.as_ref())?;
        if node_type == "variable:extractor" {
            let raw = data
                .clone()
                .pipe_serialize()
                .get("source_node_id")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());
            let resolved = match raw {
                Some(raw) if !raw.is_empty() => flow
                    .nodes
                    .iter()
                    .find(|n| n.uuid == raw || n.name == raw)
                    .map(|n| n.uuid.clone()),
                _ => flow
                    .nodes
                    .iter()
                    .rev()
                    .find(|n| is_producer_node(&n.node_type))
                    .map(|n| n.uuid.clone()),
            };
            if let Some(u) = resolved {
                set_data_field(&mut data, "source_node_id", json!(u))?;
            }
        }
        let on_error = args
            .get("on_error")
            .and_then(|v| v.as_str())
            .and_then(|s| serde_json::from_value::<ExecutionErrorStrategy>(json!(s)).ok());
        flow.nodes.push(Node {
            uuid: uuid.clone(),
            node_type: node_type.clone(),
            name: name.clone(),
            position: position.clone(),
            data,
            ports: None,
            has_breakpoint: None,
            on_error,
        });
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "node_uuid": uuid,
            "name": name,
            "type": node_type,
            "position": { "x": position.x, "y": position.y },
        }))
    }

    async fn tool_update_node_config(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let uuid = args
            .get("node_uuid")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: node_uuid".to_string())?
            .to_string();
        let registry = self.registry_arc().await;
        let Some(node_idx) = flow.nodes.iter().position(|n| n.uuid == uuid) else {
            return Err(format!("Node with UUID \"{}\" not found.", uuid));
        };
        let mut updated_fields: Vec<String> = Vec::new();
        if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
            flow.nodes[node_idx].name = name.to_string();
            updated_fields.push("name".to_string());
        }
        if let Some(on_error_str) = args.get("on_error").and_then(|v| v.as_str()) {
            if let Ok(strategy) =
                serde_json::from_value::<ExecutionErrorStrategy>(json!(on_error_str))
            {
                flow.nodes[node_idx].on_error = Some(strategy);
                updated_fields.push("on_error".to_string());
            }
        }
        if let Some(config) = args.get("config").and_then(|v| v.as_object()) {
            let node_type = flow.nodes[node_idx].node_type.clone();
            let current = serde_json::to_value(&flow.nodes[node_idx].data).unwrap_or_else(|_| json!({}));
            let mut merged = current.as_object().cloned().unwrap_or_default();
            for (k, v) in config {
                merged.insert(k.clone(), v.clone());
            }
            let mut new_data = build_node_data(&node_type, &Value::Object(merged), registry.as_ref())?;
            if node_type == "variable:extractor" {
                let raw = new_data
                    .clone()
                    .pipe_serialize()
                    .get("source_node_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string());
                if let Some(raw) = raw {
                    if !raw.is_empty() {
                        if let Some(m) = flow
                            .nodes
                            .iter()
                            .find(|n| n.uuid == raw || n.name == raw)
                        {
                            set_data_field(&mut new_data, "source_node_id", json!(m.uuid.clone()))?;
                        }
                    }
                }
            }
            flow.nodes[node_idx].data = new_data;
            updated_fields.push("data".to_string());
        }
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "node_uuid": uuid,
            "updated_fields": updated_fields,
        }))
    }

    async fn tool_connect_nodes(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let source_uuid = args
            .get("source_node_uuid")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: source_node_uuid".to_string())?
            .to_string();
        let target_uuid = args
            .get("target_node_uuid")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: target_node_uuid".to_string())?
            .to_string();
        let Some(source) = flow.nodes.iter().find(|n| n.uuid == source_uuid).cloned() else {
            return Err(format!("Source node \"{}\" not found.", source_uuid));
        };
        let Some(target) = flow.nodes.iter().find(|n| n.uuid == target_uuid).cloned() else {
            return Err(format!("Target node \"{}\" not found.", target_uuid));
        };
        let (source_port, target_port) = resolve_default_ports(
            &source.node_type,
            &target.node_type,
            args.get("source_port_id").and_then(|v| v.as_str()),
            args.get("target_port_id").and_then(|v| v.as_str()),
        );
        let conn_id = format!(
            "conn_{}_{}_to_{}_{}",
            source_uuid, source_port, target_uuid, target_port
        );
        flow.connections.push(Connection {
            id: conn_id.clone(),
            source_node_uuid: source_uuid.clone(),
            source_port_id: source_port.clone(),
            target_node_uuid: target_uuid.clone(),
            target_port_id: target_port.clone(),
        });
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "connection_id": conn_id,
            "source": format!("{}:{}", source_uuid, source_port),
            "target": format!("{}:{}", target_uuid, target_port),
        }))
    }

    async fn tool_disconnect_nodes(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        if let Some(conn_id) = args.get("connection_id").and_then(|v| v.as_str()) {
            flow.connections.retain(|c| c.id != conn_id);
            self.commit_flow(flow).await?;
            return Ok(json!({"success": true, "removed_connection_id": conn_id}));
        }
        let source = args.get("source_node_uuid").and_then(|v| v.as_str());
        let target = args.get("target_node_uuid").and_then(|v| v.as_str());
        if let (Some(source), Some(target)) = (source, target) {
            let found = flow
                .connections
                .iter()
                .find(|c| c.source_node_uuid == source && c.target_node_uuid == target)
                .map(|c| c.id.clone());
            if let Some(id) = found {
                flow.connections.retain(|c| c.id != id);
                self.commit_flow(flow).await?;
                return Ok(json!({"success": true, "removed_connection_id": id}));
            }
            return Err("No matching connection found between specified nodes.".to_string());
        }
        Err("Either connection_id or both source and target UUIDs must be provided.".to_string())
    }

    async fn tool_auto_layout(&self, args: &Value) -> Result<Value, String> {
        let Some(mut flow) = self.current_flow().await else {
            return Ok(json!({"success": true, "node_count": 0}));
        };
        if flow.nodes.is_empty() {
            return Ok(json!({"success": true, "node_count": 0}));
        }
        let direction = args
            .get("direction")
            .and_then(|v| v.as_str())
            .unwrap_or("LR")
            .to_string();
        let mode = args
            .get("mode")
            .and_then(|v| v.as_str())
            .unwrap_or("adaptive")
            .to_string();
        let node_count = flow.nodes.len();
        apply_layered_layout(&mut flow);
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "node_count": node_count,
            "direction": direction,
            "mode": mode,
        }))
    }

    async fn tool_delete_nodes(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let uuids: Vec<String> = args
            .get("node_uuids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let count = uuids.len();
        let set: HashSet<String> = uuids.into_iter().collect();
        flow.nodes.retain(|n| !set.contains(&n.uuid));
        flow.connections.retain(|c| {
            !set.contains(&c.source_node_uuid) && !set.contains(&c.target_node_uuid)
        });
        self.commit_flow(flow).await?;
        Ok(json!({"success": true, "deleted_count": count}))
    }

    async fn tool_clear_canvas(&self) -> Result<Value, String> {
        let Some(mut flow) = self.current_flow().await else {
            return Ok(json!({"success": true, "cleared_nodes": 0}));
        };
        let count = flow.nodes.len();
        flow.nodes.clear();
        flow.connections.clear();
        self.commit_flow(flow).await?;
        Ok(json!({"success": true, "cleared_nodes": count}))
    }

    async fn tool_get_node_detail(&self, args: &Value) -> Result<Value, String> {
        let flow = self.require_flow().await?;
        let target = if let Some(uuid) = args.get("node_uuid").and_then(|v| v.as_str()) {
            flow.nodes.iter().find(|n| n.uuid == uuid)
        } else if let Some(name) = args.get("node_name").and_then(|v| v.as_str()) {
            let lower = name.to_lowercase();
            flow.nodes
                .iter()
                .find(|n| n.name.to_lowercase() == lower)
        } else {
            None
        };
        let Some(target) = target else {
            let available: Vec<String> = flow
                .nodes
                .iter()
                .map(|n| format!("\"{}\" ({})", n.name, n.uuid))
                .collect();
            return Err(format!(
                "Node not found. Available nodes: {}",
                available.join(", ")
            ));
        };
        let incoming: Vec<Value> = flow
            .connections
            .iter()
            .filter(|c| c.target_node_uuid == target.uuid)
            .map(|c| {
                let src = flow.nodes.iter().find(|n| n.uuid == c.source_node_uuid);
                json!({
                    "source_node_uuid": c.source_node_uuid,
                    "source_node_name": src.map(|n| n.name.clone()),
                    "source_port": c.source_port_id,
                    "target_port": c.target_port_id,
                })
            })
            .collect();
        let outgoing: Vec<Value> = flow
            .connections
            .iter()
            .filter(|c| c.source_node_uuid == target.uuid)
            .map(|c| {
                let tgt = flow.nodes.iter().find(|n| n.uuid == c.target_node_uuid);
                json!({
                    "target_node_uuid": c.target_node_uuid,
                    "target_node_name": tgt.map(|n| n.name.clone()),
                    "source_port": c.source_port_id,
                    "target_port": c.target_port_id,
                })
            })
            .collect();
        let node_report = {
            let report = self.last_report.read().await;
            report
                .as_ref()
                .and_then(|r| r.node_reports.iter().find(|nr| nr.node_uuid == target.uuid).cloned())
        };
        let last_execution = node_report.map(|nr| {
            json!({
                "status": nr.status,
                "duration_ms": nr.duration_ms,
                "error": nr.error,
                "resolved_config": nr.resolved_config,
                "output_data": nr.output_data,
                "input_data": nr.input_data,
            })
        });
        let on_error = target
            .on_error
            .clone()
            .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
            .unwrap_or_else(|| json!("route_to_false"));
        Ok(json!({
            "success": true,
            "node": {
                "uuid": target.uuid,
                "name": target.name,
                "type": target.node_type,
                "on_error": on_error,
                "position": { "x": target.position.x, "y": target.position.y },
                "config": serde_json::to_value(&target.data).unwrap_or(Value::Null),
            },
            "connections": { "incoming": incoming, "outgoing": outgoing },
            "last_execution": last_execution.unwrap_or(Value::Null),
        }))
    }

    async fn tool_get_node_type_schema(&self, args: &Value) -> Result<Value, String> {
        let node_type = args
            .get("node_type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: node_type".to_string())?;
        let registry = self.registry_arc().await;
        let meta = registry
            .all_metadata()
            .into_iter()
            .find(|m| m.type_id == node_type);
        match meta {
            Some(meta) => {
                let mut obj = Map::new();
                obj.insert("success".into(), json!(true));
                obj.insert("node_type".into(), json!(node_type));
                obj.insert(
                    "builtin_schema".into(),
                    meta.config_schema.clone().unwrap_or(Value::Null),
                );
                obj.insert("default_config".into(), meta.default_config.clone());
                obj.insert(
                    "ports".into(),
                    serde_json::to_value(&meta.ports).unwrap_or(Value::Null),
                );
                Ok(Value::Object(obj))
            }
            None => Ok(json!({
                "success": true,
                "node_type": node_type,
                "builtin_schema": Value::Null,
                "default_config": { "type": node_type },
                "ports": [],
                "hint": "This may be a plugin or custom node type. Inspect default_config for available fields.",
            })),
        }
    }

    async fn tool_get_flow_nodes_config(&self, args: &Value) -> Result<Value, String> {
        let flow = self.require_flow().await?;
        let filter: Option<Vec<String>> = args
            .get("node_uuids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty());
        let total = flow.nodes.len();
        let nodes: Vec<&Node> = match &filter {
            Some(f) => flow.nodes.iter().filter(|n| f.contains(&n.uuid)).collect(),
            None => flow.nodes.iter().collect(),
        };
        let nodes_json: Vec<Value> = nodes
            .iter()
            .map(|n| {
                json!({
                    "uuid": n.uuid,
                    "name": n.name,
                    "type": n.node_type,
                    "on_error": n.on_error.clone().map(|e| serde_json::to_value(e).unwrap_or(Value::Null)).unwrap_or_else(|| json!("route_to_false")),
                    "data": serde_json::to_value(&n.data).unwrap_or(Value::Null),
                })
            })
            .collect();
        Ok(json!({
            "success": true,
            "total_flow_nodes": total,
            "matched_nodes_count": nodes_json.len(),
            "nodes": nodes_json,
        }))
    }

    async fn tool_generate_or_update_script(&self, args: &Value) -> Result<Value, String> {
        let mut flow = self.require_flow().await?;
        let script = args
            .get("script")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: script".to_string())?
            .to_string();
        let node_uuid = args.get("node_uuid").and_then(|v| v.as_str());
        let target_idx = node_uuid.and_then(|u| flow.nodes.iter().position(|n| n.uuid == u));
        if let Some(idx) = target_idx {
            let mut data_value = serde_json::to_value(&flow.nodes[idx].data).unwrap_or_else(|_| json!({}));
            if let Some(obj) = data_value.as_object_mut() {
                obj.insert("type".into(), json!("script"));
                obj.insert("script".into(), json!(script));
            }
            flow.nodes[idx].data = serde_json::from_value::<NodeData>(data_value)
                .map_err(|e| format!("Invalid script config: {}", e))?;
            let name = flow.nodes[idx].name.clone();
            self.commit_flow(flow).await?;
            return Ok(json!({
                "success": true,
                "node_uuid": node_uuid.unwrap_or_default(),
                "action": "updated",
                "name": name,
            }));
        }
        let registry = self.registry_arc().await;
        let new_uuid = uuid::Uuid::new_v4().to_string();
        let node_name = args
            .get("node_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("SCRIPT_{}", flow.nodes.len() + 1));
        let position = if let Some(last) = flow.nodes.last() {
            NodePosition {
                x: last.position.x + 220.0,
                y: last.position.y,
            }
        } else {
            NodePosition { x: 150.0, y: 150.0 }
        };
        let data = build_node_data("script", &json!({"script": script}), registry.as_ref())?;
        flow.nodes.push(Node {
            uuid: new_uuid.clone(),
            node_type: "script".to_string(),
            name: node_name.clone(),
            position,
            data,
            ports: None,
            has_breakpoint: None,
            on_error: None,
        });
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "node_uuid": new_uuid,
            "action": "created",
            "name": node_name,
        }))
    }

    // ===================== Flow file tools =====================

    async fn tool_list_flows(&self) -> Result<Value, String> {
        let list = storage::list_flow_files(&self.flows_dir)?;
        let flows: Vec<Value> = list
            .iter()
            .map(|f| {
                json!({
                    "uuid": f.uuid,
                    "name": f.name,
                    "filePath": f.file_path,
                    "updatedAt": f.updated_at,
                    "folderPath": f.folder_path,
                })
            })
            .collect();
        Ok(json!({
            "success": true,
            "count": flows.len(),
            "flows": flows,
        }))
    }

    async fn tool_create_flow(&self, args: &Value) -> Result<Value, String> {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: name".to_string())?
            .to_string();
        let description = args
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let folder_path = args
            .get("folder_path")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let uuid = uuid::Uuid::new_v4().to_string();
        let flow = Flow {
            uuid: uuid.clone(),
            name: name.clone(),
            description,
            initial_variables: Some(HashMap::new()),
            setup: None,
            nodes: vec![Node {
                uuid: uuid::Uuid::new_v4().to_string(),
                node_type: "entry".to_string(),
                name: "ENTRY".to_string(),
                position: NodePosition { x: 100.0, y: 150.0 },
                data: NodeData::Entry(EntryConfig::default()),
                ports: None,
                has_breakpoint: None,
                on_error: None,
            }],
            connections: Vec::new(),
            teardown: None,
        };
        storage::save_flow_file(&flow, &self.flows_dir)?;
        let mut actual_folder_path = String::new();
        if let Some(fp) = &folder_path {
            if let Err(err) = storage::move_flow_to_folder(&uuid, &self.flows_dir, fp) {
                log::warn!("[ai] failed to move flow to folder {}: {}", fp, err);
            } else {
                actual_folder_path = fp.clone();
            }
        }
        let (_, resolved_path) = storage::load_flow_file_with_path(&uuid, &self.flows_dir)?;
        let file_path = Some(resolved_path.to_string_lossy().to_string());
        *self.active_flow_path.write().await = Some(resolved_path);
        *self.active_flow.write().await = Some(flow);
        Ok(json!({
            "success": true,
            "uuid": uuid,
            "name": name,
            "file_path": file_path,
            "folder_path": actual_folder_path,
        }))
    }

    async fn tool_open_flow(&self, args: &Value) -> Result<Value, String> {
        let list = storage::list_flow_files(&self.flows_dir)?;
        let uuid_arg = args
            .get("uuid")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let name_arg = args
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let mut target: Option<String> = None;
        if let Some(uuid) = uuid_arg {
            if let Some(meta) = list
                .iter()
                .find(|f| f.file_path == uuid || f.uuid == uuid)
            {
                target = Some(meta.file_path.clone());
            } else {
                target = Some(uuid.to_string());
            }
        } else if let Some(name) = name_arg {
            let lower = name.to_lowercase();
            if let Some(meta) = list.iter().find(|f| f.name.to_lowercase() == lower) {
                target = Some(meta.file_path.clone());
            }
        }
        let Some(target) = target else {
            return Err("Flow UUID or valid name must be provided to open a flow.".to_string());
        };
        let (flow_file, file_path) = storage::load_flow_file_with_path(&target, &self.flows_dir)?;
        let flow = flow_file.flow;
        *self.active_flow_path.write().await = Some(file_path.clone());
        *self.active_flow.write().await = Some(flow.clone());
        Ok(json!({
            "success": true,
            "uuid": flow.uuid,
            "name": flow.name,
            "file_path": file_path.to_string_lossy().to_string(),
            "node_count": flow.nodes.len(),
            "connection_count": flow.connections.len(),
        }))
    }

    async fn tool_save_current_flow(&self) -> Result<Value, String> {
        let flow = self
            .current_flow()
            .await
            .ok_or_else(|| "No active flow to save.".to_string())?;
        let file_path = self.persist_flow(&flow).await?;
        Ok(json!({
            "success": true,
            "uuid": flow.uuid,
            "name": flow.name,
            "file_path": file_path,
        }))
    }

    // ===================== Environment tools =====================

    async fn tool_list_environments(&self) -> Result<Value, String> {
        let metas = storage::list_environment_files(&self.environments_dir)?;
        let mut envs: Vec<Value> = Vec::new();
        for meta in &metas {
            let variables = storage::load_environment_file_raw(&meta.name, false, &self.environments_dir)
                .map(|env| env.variables)
                .unwrap_or_default();
            let var_map: Map<String, Value> =
                variables.into_iter().collect();
            envs.push(json!({
                "name": meta.name,
                "variable_count": var_map.len(),
                "variables": Value::Object(var_map),
                "has_local_override": meta.has_local_override,
            }));
        }
        let active = { self.active_environment.read().await.clone() };
        Ok(json!({
            "success": true,
            "active_environment": active,
            "environments": envs,
        }))
    }

    async fn tool_set_environment_variable(&self, args: &Value) -> Result<Value, String> {
        let env_name = args
            .get("env_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: env_name".to_string())?
            .to_string();
        let key = args
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: key".to_string())?
            .to_string();
        let value = args
            .get("value")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: value".to_string())?
            .to_string();
        let mut env = storage::load_environment_file_raw(&env_name, false, &self.environments_dir)
            .unwrap_or_else(|_| EnvironmentSet {
                name: env_name.clone(),
                description: None,
                variables: HashMap::new(),
            });
        env.variables.insert(key.clone(), json!(value));
        storage::save_environment_file(&env, false, &self.environments_dir)?;
        Ok(json!({
            "success": true,
            "env_name": env_name,
            "key": key,
            "value": value,
        }))
    }

    async fn tool_set_flow_variable(&self, args: &Value) -> Result<Value, String> {
        let key = args
            .get("key")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required \"key\".".to_string())?
            .to_string();
        let value = args.get("value").cloned().unwrap_or(Value::Null);
        let mut flow = self.require_flow().await?;
        let vars = flow.initial_variables.get_or_insert_with(HashMap::new);
        vars.insert(key.clone(), value);
        self.commit_flow(flow).await?;
        Ok(json!({ "success": true, "key": key }))
    }

    async fn tool_remove_flow_variable(&self, args: &Value) -> Result<Value, String> {
        let key = args
            .get("key")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing required \"key\".".to_string())?
            .to_string();
        let mut flow = self.require_flow().await?;
        let removed = flow
            .initial_variables
            .as_mut()
            .and_then(|vars| vars.remove(&key));
        if removed.is_none() {
            return Err(format!("Variable \"{key}\" not found."));
        }
        if flow
            .initial_variables
            .as_ref()
            .is_some_and(|vars| vars.is_empty())
        {
            flow.initial_variables = None;
        }
        self.commit_flow(flow).await?;
        Ok(json!({ "success": true, "key": key }))
    }

    async fn tool_switch_active_environment(&self, args: &Value) -> Result<Value, String> {
        let target = args
            .get("env_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        *self.active_environment.write().await = target.clone();
        Ok(json!({
            "success": true,
            "active_environment": target,
        }))
    }

    // ===================== Execution tools =====================

    async fn tool_validate_flow(&self) -> Result<Value, String> {
        let flow = self
            .current_flow()
            .await
            .ok_or_else(|| "No active flow to validate.".to_string())?;
        let registry = self.registry_arc().await;
        let validation = self.validate_flow_with(&flow, registry.as_ref());
        Ok(validation_to_value(&validation))
    }

    async fn tool_run_flow(&self) -> Result<Value, String> {
        let flow = self
            .current_flow()
            .await
            .ok_or_else(|| "No active flow to execute.".to_string())?;
        self.run_flow_internal(&flow).await
    }

    async fn run_flow_internal(&self, flow: &Flow) -> Result<Value, String> {
        let registry = self.registry_arc().await;
        let validation = self.validate_flow_with(flow, registry.as_ref());
        if !validation.valid {
            let diagnostic = format!(
                "Flow validation failed:\n{}",
                validation
                    .errors
                    .iter()
                    .map(|e| format!("[{}] {}", error_code_str(&e.code), e.message))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            let first_err = validation
                .errors
                .first()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "Flow validation failed".to_string());
            return Ok(json!({
                "success": false,
                "status": "invalid",
                "validation": validation_to_value(&validation),
                "failed_nodes": [],
                "failed_node_reports": [],
                "diagnostic_summary": diagnostic,
                "error": first_err,
                "execution_time_ms": 0,
            }));
        }

        let env_name = { self.active_environment.read().await.clone() };
        let env_set: Option<EnvironmentSet> = match env_name.as_deref().filter(|s| !s.is_empty()) {
            Some(name) => Some(
                storage::load_environment_file(name, &self.environments_dir)
                    .map_err(|_| format!("Environment not found: {}", name))?,
            ),
            None => None,
        };
        let merged = merge_variable_layers(
            flow.initial_variables.as_ref(),
            env_set.as_ref(),
            None,
            None,
        );
        let vars_value = Some(Value::Object(merged.into_iter().collect()));

        let mut executor = FlowExecutor::new()
            .with_registry(registry.clone())
            .with_provider(flow_engine_exec::EXEC_POLICY_PROVIDER, self.exec_policy.clone());
        if let Some(path) = self.active_flow_path.read().await.clone() {
            executor = executor.with_flow_file_path(path);
        }
        self.recent_console_errors.write().await.clear();
        let log_sender: Arc<dyn LogSender> = Arc::new(CollectingLogSender {
            errors: self.recent_console_errors.clone(),
        });
        let started = Instant::now();
        let result = executor
            .execute_flow(flow, vars_value, None, Some(log_sender))
            .await;

        let report = result.flow_report.clone();
        if let Some(rep) = &report {
            *self.last_report.write().await = Some(rep.clone());
        }

        let failed_reports: Vec<Value> = report
            .as_ref()
            .map(|rep| {
                rep.node_reports
                    .iter()
                    .filter(|nr| nr.status == ExecutionStatus::Failed)
                    .map(|nr| {
                        let error_value = match &nr.error {
                            Some(err) => json!({
                                "error_kind": error_kind_str(&err.error_kind),
                                "error_code": err.error_code.as_ref().map(error_code_str),
                                "message": err.message,
                                "stack_trace": err.stack_trace,
                            }),
                            None => Value::Null,
                        };
                        json!({
                            "node_uuid": nr.node_uuid,
                            "node_name": nr.node_name,
                            "node_type": nr.node_type,
                            "duration_ms": nr.duration_ms,
                            "error": error_value,
                            "resolved_config": nr.resolved_config,
                            "output_data": nr.output_data,
                            "input_data": nr.input_data,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let failed_nodes: Vec<String> = failed_reports
            .iter()
            .filter_map(|nr| nr.get("node_name").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        let diagnostic_summary = if !failed_reports.is_empty() {
            failed_reports
                .iter()
                .map(|f| {
                    let name = f.get("node_name").and_then(|v| v.as_str()).unwrap_or("");
                    let ntype = f.get("node_type").and_then(|v| v.as_str()).unwrap_or("");
                    let message = f
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Execution error");
                    let kind = f
                        .get("error")
                        .and_then(|e| e.get("error_kind"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("execution");
                    let code = f
                        .get("error")
                        .and_then(|e| e.get("error_code"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("none");
                    format!(
                        "Node [{}] \"{}\" failed: {} (kind: {}, code: {})",
                        ntype, name, message, kind, code
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else if let Some(err) = &result.error {
            format!("Flow execution error: {}", err)
        } else {
            "All executed nodes succeeded.".to_string()
        };
        let duration_ms = report
            .as_ref()
            .map(|r| r.duration_ms)
            .unwrap_or_else(|| started.elapsed().as_millis() as u64);
        let status_value = report
            .as_ref()
            .map(|r| serde_json::to_value(&r.status).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        let flow_error_value = report
            .as_ref()
            .and_then(|r| r.flow_error.as_ref())
            .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
            .unwrap_or(Value::Null);
        Ok(json!({
            "success": result.success,
            "execution_time_ms": duration_ms,
            "status": status_value,
            "failed_nodes": failed_nodes,
            "failed_node_reports": failed_reports,
            "diagnostic_summary": diagnostic_summary,
            "flow_error": flow_error_value,
            "error": result.error,
        }))
    }

    async fn tool_get_last_execution_report(&self) -> Result<Value, String> {
        let report = { self.last_report.read().await.clone() };
        let Some(report) = report else {
            return Ok(json!({
                "success": false,
                "message": "No execution report available. Run the flow first.",
            }));
        };
        let node_reports: Vec<Value> = report
            .node_reports
            .iter()
            .map(|nr| {
                json!({
                    "node_uuid": nr.node_uuid,
                    "name": nr.node_name,
                    "type": nr.node_type,
                    "status": nr.status,
                    "duration_ms": nr.duration_ms,
                    "error": nr.error,
                })
            })
            .collect();
        let failed_nodes: Vec<String> = report
            .node_reports
            .iter()
            .filter(|nr| nr.status == ExecutionStatus::Failed)
            .map(|nr| nr.node_name.clone())
            .collect();
        Ok(json!({
            "success": true,
            "flow_name": report.flow_name,
            "status": report.status,
            "duration_ms": report.duration_ms,
            "statistics": serde_json::to_value(&report.statistics).unwrap_or(Value::Null),
            "node_reports": node_reports,
            "failed_nodes": failed_nodes,
        }))
    }

    async fn tool_diagnose_flow_errors(&self, args: &Value) -> Result<Value, String> {
        let flow = self
            .current_flow()
            .await
            .ok_or_else(|| "No active flow to diagnose.".to_string())?;
        let report = { self.last_report.read().await.clone() };
        let node_filter = args.get("node_uuid").and_then(|v| v.as_str());
        let failed_reports: Vec<&flow_engine_core::report::NodeExecutionReport> = report
            .as_ref()
            .map(|r| {
                r.node_reports
                    .iter()
                    .filter(|nr| nr.status == ExecutionStatus::Failed)
                    .filter(|nr| node_filter.map(|f| nr.node_uuid == f).unwrap_or(true))
                    .collect()
            })
            .unwrap_or_default();

        let mut topology_warnings: Vec<String> = Vec::new();
        let connected_targets: HashSet<&str> = flow
            .connections
            .iter()
            .map(|c| c.target_node_uuid.as_str())
            .collect();
        let connected_sources: HashSet<&str> = flow
            .connections
            .iter()
            .map(|c| c.source_node_uuid.as_str())
            .collect();
        for node in &flow.nodes {
            if node.node_type != "entry" && !connected_targets.contains(node.uuid.as_str()) {
                topology_warnings.push(format!(
                    "Node [{}] \"{}\" has no incoming connection from upstream.",
                    node.node_type, node.name
                ));
            }
            if node.node_type != "end" && !connected_sources.contains(node.uuid.as_str()) {
                topology_warnings.push(format!(
                    "Node [{}] \"{}\" has no outgoing connection to downstream.",
                    node.node_type, node.name
                ));
            }
        }

        let mut diagnoses: Vec<Value> = Vec::new();
        for nr in &failed_reports {
            let node_obj = flow.nodes.iter().find(|n| n.uuid == nr.node_uuid);
            let err_msg = nr
                .error
                .as_ref()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "Execution failed".to_string());
            let err_kind = nr
                .error
                .as_ref()
                .map(|e| error_kind_str(&e.error_kind))
                .unwrap_or_else(|| "execution".to_string());
            let err_code = nr
                .error
                .as_ref()
                .and_then(|e| e.error_code.as_ref())
                .map(error_code_str)
                .unwrap_or_default();
            let mut possible_root_cause = format!("[{}] Execution error: {}", err_kind, err_msg);
            let mut suggestions: Vec<String> = Vec::new();
            match nr.node_type.as_str() {
                "http:request" => {
                    let cfg = node_obj
                        .and_then(|n| serde_json::to_value(&n.data).ok())
                        .unwrap_or_else(|| json!({}));
                    let url = cfg.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    if url.is_empty() || url == "https://httpbin.org/get" {
                        possible_root_cause =
                            "HTTP node is using empty or placeholder URL.".to_string();
                        suggestions.push(
                            "Direction 1: Update node config with the actual target API URL."
                                .to_string(),
                        );
                    } else if err_msg.contains("401")
                        || err_msg.contains("Unauthorized")
                        || err_code == "E_HTTP_STATUS_ERROR"
                    {
                        possible_root_cause = "Target API returned 401 Unauthorized, likely due to missing, expired, or invalid authorization token.".to_string();
                        suggestions.push("Direction 1: Check and update the Authorization header with a valid token or variable interpolation like {{variables.token}}.".to_string());
                        suggestions.push("Direction 2: Prepend an authentication/login request step to extract the token automatically.".to_string());
                    } else if err_msg.contains("404") || err_msg.contains("Not Found") {
                        possible_root_cause = "Target API returned 404 Not Found. The URL path or resource identifier does not exist.".to_string();
                        suggestions.push("Direction 1: Verify the URL endpoint path and parameter values.".to_string());
                    } else if err_msg.contains("Connection refused") || err_code == "E_CONN_REFUSED" {
                        possible_root_cause = "Connection refused. The target server is either not running or the port is incorrect.".to_string();
                        suggestions.push("Direction 1: Verify target host and port in node config.".to_string());
                        suggestions.push("Direction 2: Ensure local test server or backend service is active.".to_string());
                    } else {
                        suggestions.push("Direction 1: Review request method, headers, and request body format.".to_string());
                        suggestions.push("Direction 2: Increase timeout_ms or enable retry_count.".to_string());
                    }
                }
                "assertion" => {
                    possible_root_cause = format!("Assertion condition not met: {}", err_msg);
                    suggestions.push("Direction 1: Adjust assertion operator or expected value to match upstream actual output.".to_string());
                    suggestions.push("Direction 2: Check upstream step to see why it produced unexpected output.".to_string());
                }
                "script" => {
                    possible_root_cause = format!("JavaScript runtime error in sandbox: {}", err_msg);
                    suggestions.push("Direction 1: Fix JavaScript code syntax or object property access.".to_string());
                    suggestions.push("Direction 2: Check preceding step response structure accessed via context.steps.<id>.response.body.".to_string());
                }
                "flow:sub" => {
                    let failed_child = nr
                        .sub_flow_report
                        .as_ref()
                        .and_then(|sr| sr.node_reports.iter().find(|c| c.status == ExecutionStatus::Failed));
                    if let Some(child) = failed_child {
                        let sub_name = nr
                            .sub_flow_report
                            .as_ref()
                            .map(|sr| sr.flow_name.clone())
                            .unwrap_or_else(|| "child".to_string());
                        let child_msg = child
                            .error
                            .as_ref()
                            .map(|e| e.message.clone())
                            .unwrap_or_else(|| "failed".to_string());
                        possible_root_cause = format!(
                            "Subflow [{}] failed at internal node \"{}\" ({}): {}",
                            sub_name, child.node_name, child.node_type, child_msg
                        );
                        suggestions.push(format!(
                            "Direction 1: Inspect and fix failed child node \"{}\" inside subflow target.",
                            child.node_name
                        ));
                        suggestions.push("Direction 2: Check input variable mappings passed from parent to child flow.".to_string());
                    } else {
                        possible_root_cause = format!("Subflow execution failed: {}", err_msg);
                        suggestions.push("Direction 1: Verify target_flow_id or target_flow_path exists and is accessible.".to_string());
                        suggestions.push("Direction 2: Check variable inheritance and output mapping settings.".to_string());
                    }
                }
                _ => {
                    suggestions.push(format!(
                        "Direction 1: Review {} node parameters and connection credentials.",
                        nr.node_type
                    ));
                }
            }
            diagnoses.push(json!({
                "node_uuid": nr.node_uuid,
                "node_name": nr.node_name,
                "node_type": nr.node_type,
                "error_message": err_msg,
                "possible_root_cause": possible_root_cause,
                "suggested_repair_directions": suggestions,
            }));
        }

        let recent_console_errors: Vec<String> = {
            let errors = self.recent_console_errors.read().await;
            errors.iter().rev().take(5).rev().cloned().collect()
        };
        let overall_status = report
            .as_ref()
            .map(|r| serde_json::to_value(&r.status).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "not_executed".to_string()))
            .unwrap_or_else(|| "not_executed".to_string());
        Ok(json!({
            "success": true,
            "has_execution_report": report.is_some(),
            "overall_status": overall_status,
            "failed_count": failed_reports.len(),
            "diagnoses": diagnoses,
            "topology_warnings": topology_warnings,
            "recent_console_errors": recent_console_errors,
            "instruction_for_assistant": "Present the root causes clearly to the user, propose the suggested repair directions, and explicitly ask the user whether to proceed with repair and which direction they prefer.",
        }))
    }

    // ===================== Workspace tools =====================

    async fn resolve_workspace(&self, args: &Value) -> Result<PathBuf, String> {
        let configured = match &self.workspace_dir {
            Some(root) => Some(std::fs::canonicalize(root).map_err(|e| {
                format!(
                    "Workspace directory does not exist: {} ({})",
                    root.display(),
                    e
                )
            })?),
            None => None,
        };
        if let Some(dir) = args.get("workspace_dir").and_then(|v| v.as_str()) {
            if !dir.trim().is_empty() {
                let raw = Path::new(dir);
                let candidate = if raw.is_absolute() {
                    raw.to_path_buf()
                } else if let Some(root) = &configured {
                    root.join(raw)
                } else {
                    raw.to_path_buf()
                };
                let canonical = std::fs::canonicalize(&candidate).map_err(|e| {
                    format!("Workspace directory does not exist: {} ({})", candidate.display(), e)
                })?;
                if !canonical.is_dir() {
                    return Err(format!(
                        "Workspace path is not a directory: {}",
                        canonical.display()
                    ));
                }
                if let Some(root) = &configured {
                    if !canonical.starts_with(root) {
                        return Err(format!(
                            "Workspace directory is outside the active workspace: {}",
                            dir
                        ));
                    }
                }
                return Ok(canonical);
            }
        }
        configured.ok_or_else(|| "No active workspace linked. Please link a local project folder first or supply \"workspace_dir\".".to_string())
    }

    async fn tool_scan_project_structure(&self, args: &Value) -> Result<Value, String> {
        let dir = self.resolve_workspace(args).await?;
        let scan = flow_engine_core::workspace::scan_workspace(&dir, 6)?;
        let guidance = if !scan.spec_files.is_empty() {
            format!(
                "Detected API spec file(s): {}. Use \"inspect_api_spec\" to parse endpoints directly.",
                scan.spec_files.join(", ")
            )
        } else {
            "No API spec detected. Use \"search_project_code\" and \"read_source_code\" to inspect route definitions.".to_string()
        };
        Ok(json!({
            "workspace": dir.to_string_lossy().to_string(),
            "tech_stack": scan.tech_stack,
            "config_files": scan.config_files,
            "spec_files": scan.spec_files,
            "key_directories": scan.key_directories,
            "guidance": guidance,
        }))
    }

    async fn tool_search_project_code(&self, args: &Value) -> Result<Value, String> {
        let pattern = args
            .get("pattern")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: pattern".to_string())?;
        let dir = self.resolve_workspace(args).await?;
        let ext = args.get("ext").and_then(|v| v.as_str());
        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(20) as usize;
        let matches = flow_engine_core::workspace::search_workspace_code(
            &dir,
            pattern,
            ext,
            max_results,
        )?;
        let matches_json: Vec<Value> = matches
            .iter()
            .map(|m| {
                json!({
                    "file": m.file,
                    "line_number": m.line_number,
                    "line_content": m.line_content,
                })
            })
            .collect();
        Ok(json!({
            "pattern": pattern,
            "matches_count": matches_json.len(),
            "matches": matches_json,
        }))
    }

    async fn resolve_source_path(&self, args: &Value) -> Result<(String, PathBuf), String> {
        let file_path = args
            .get("file_path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: file_path".to_string())?
            .to_string();
        let trimmed = file_path.trim();
        let root = match &self.workspace_dir {
            Some(root) => Some(std::fs::canonicalize(root).map_err(|e| {
                format!(
                    "Workspace directory does not exist: {} ({})",
                    root.display(),
                    e
                )
            })?),
            None => None,
        };
        let path = Path::new(trimmed);
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(root) = &root {
            root.join(trimmed)
        } else {
            PathBuf::from(trimmed)
        };
        let canonical = std::fs::canonicalize(&full).map_err(|e| {
            format!("Source file not found: {} ({})", full.display(), e)
        })?;
        if let Some(root) = &root {
            if !canonical.starts_with(root) {
                return Err(format!(
                    "File path is outside the active workspace: {}",
                    file_path
                ));
            }
        }
        Ok((file_path, canonical))
    }

    async fn tool_read_source_code(&self, args: &Value) -> Result<Value, String> {
        let (file, full) = self.resolve_source_path(args).await?;
        let start_line = args
            .get("start_line")
            .and_then(|v| v.as_u64())
            .unwrap_or(1) as usize;
        let max_lines = args
            .get("max_lines")
            .and_then(|v| v.as_u64())
            .unwrap_or(100) as usize;
        let max_lines = max_lines.clamp(1, 200);
        let content = flow_engine_core::workspace::read_workspace_slice(&full, start_line, max_lines)?;
        Ok(json!({
            "file": file,
            "full_path": full.to_string_lossy().to_string(),
            "start_line": start_line,
            "content": content,
        }))
    }

    async fn tool_inspect_api_spec(&self, args: &Value) -> Result<Value, String> {
        let (file, full) = self.resolve_source_path(args).await?;
        let spec = flow_engine_core::workspace::inspect_api_spec(&full)?;
        Ok(json!({
            "file": file,
            "full_path": full.to_string_lossy().to_string(),
            "spec": spec,
        }))
    }

    // ===================== Datasource tools =====================

    async fn tool_list_datasource_plugins(&self) -> Result<Value, String> {
        let manager = { self.plugin_manager.read().await.clone() };
        let Some(manager) = manager else {
            return Ok(json!({"success": true, "datasources": []}));
        };
        let descriptions: Vec<Value> = manager
            .list_datasources()
            .into_iter()
            .map(|ds| {
                let conns: Vec<&DatasourceConnection> = self
                    .datasource_connections
                    .values()
                    .filter(|c| c.datasource_id == ds.id)
                    .collect();
                let connections: Vec<Value> = conns
                    .iter()
                    .map(|c| json!({"id": c.id, "name": if c.name.is_empty() { c.id.clone() } else { c.name.clone() }}))
                    .collect();
                json!({
                    "id": ds.id,
                    "display_name": ds.display_name,
                    "auth": serde_json::to_value(&ds.auth).unwrap_or(Value::Null),
                    "resources": serde_json::to_value(&ds.resources).unwrap_or(Value::Null),
                    "connected": !conns.is_empty(),
                    "connections": connections,
                })
            })
            .collect();
        Ok(json!({"success": true, "datasources": descriptions}))
    }

    fn resolve_datasource_connection(
        &self,
        datasource_id: &str,
        connection_id: Option<&str>,
    ) -> Result<DatasourceConnection, String> {
        let found = match connection_id {
            Some(cid) => self.datasource_connections.get(cid).cloned(),
            None => self
                .datasource_connections
                .values()
                .find(|c| c.datasource_id == datasource_id)
                .cloned(),
        };
        found.ok_or_else(|| {
            format!(
                "No datasource connection configured for {}; pass --datasource-config <file>",
                datasource_id
            )
        })
    }

    async fn tool_browse_datasource(&self, args: &Value) -> Result<Value, String> {
        let datasource_id = args
            .get("datasource_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: datasource_id".to_string())?
            .to_string();
        let resource_id = args
            .get("resource_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: resource_id".to_string())?
            .to_string();
        let parent_id = args
            .get("parent_id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let connection_id = args.get("connection_id").and_then(|v| v.as_str());
        let conn = self.resolve_datasource_connection(&datasource_id, connection_id)?;
        let manager = {
            self.plugin_manager.read().await.clone()
        }
        .ok_or_else(|| "Plugin manager not available".to_string())?;
        let params = serde_json::to_value(BrowseParams {
            config: conn.config,
            resource_id: resource_id.clone(),
            parent_id: parent_id.clone(),
            page: 1,
            size: 100,
        })
        .map_err(|e| e.to_string())?;
        let result = manager
            .datasource_call(&datasource_id, BROWSE_METHOD, params)
            .await
            .map_err(|e| e.to_string())?;
        let items: Vec<DataItem> = serde_json::from_value(result).map_err(|e| e.to_string())?;
        let items_json: Vec<Value> = items
            .iter()
            .map(|it| {
                json!({
                    "id": it.id,
                    "name": it.name,
                    "protocol": it.protocol,
                    "method": it.method,
                    "path": it.path,
                    "summary": it.summary,
                    "extra": it.extra,
                })
            })
            .collect();
        Ok(json!({
            "success": true,
            "datasource_id": datasource_id,
            "resource_id": resource_id,
            "parent_id": parent_id,
            "count": items_json.len(),
            "items": items_json,
        }))
    }

    async fn tool_import_datasource_item(&self, args: &Value) -> Result<Value, String> {
        let datasource_id = args
            .get("datasource_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: datasource_id".to_string())?
            .to_string();
        let item_id = args
            .get("item_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: item_id".to_string())?
            .to_string();
        let connection_id = args.get("connection_id").and_then(|v| v.as_str());
        let custom_name = args.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
        let mut flow = self.require_flow().await?;
        let conn = self.resolve_datasource_connection(&datasource_id, connection_id)?;
        let manager = {
            self.plugin_manager.read().await.clone()
        }
        .ok_or_else(|| "Plugin manager not available".to_string())?;
        let params = serde_json::to_value(GetTemplatesParams {
            config: conn.config,
            item_ids: vec![item_id.clone()],
        })
        .map_err(|e| e.to_string())?;
        let result = manager
            .datasource_call(&datasource_id, GET_TEMPLATES_METHOD, params)
            .await
            .map_err(|e| e.to_string())?;
        let templates: Vec<NodeTemplate> =
            serde_json::from_value(result).map_err(|e| e.to_string())?;
        let Some(tpl) = templates.into_iter().next() else {
            return Err(format!(
                "Failed to convert datasource item \"{}\" into node template.",
                item_id
            ));
        };
        let new_uuid = uuid::Uuid::new_v4().to_string();
        let node_name = custom_name
            .or_else(|| if tpl.name.is_empty() { None } else { Some(tpl.name.clone()) })
            .unwrap_or_else(|| format!("IMPORT_{}", item_id));
        let position = if let Some(last) = flow.nodes.last() {
            NodePosition {
                x: last.position.x + 220.0,
                y: last.position.y,
            }
        } else {
            NodePosition { x: 150.0, y: 150.0 }
        };
        let node_type = if tpl.type_id.is_empty() {
            "http:request".to_string()
        } else {
            tpl.type_id.clone()
        };
        let data_json = if tpl.data.is_null() {
            json!({"type": "http:request"})
        } else {
            tpl.data
        };
        let data = serde_json::from_value::<NodeData>(data_json.clone())
            .unwrap_or(NodeData::Plugin(data_json));
        flow.nodes.push(Node {
            uuid: new_uuid.clone(),
            node_type: node_type.clone(),
            name: node_name.clone(),
            position,
            data,
            ports: None,
            has_breakpoint: None,
            on_error: None,
        });
        self.commit_flow(flow).await?;
        Ok(json!({
            "success": true,
            "node_uuid": new_uuid,
            "name": node_name,
            "type": node_type,
        }))
    }

    // ===================== Plugin tools =====================

    async fn tool_list_plugins(&self) -> Result<Value, String> {
        let host_version =
            std::env::var("MPE_HOST_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string());
        let loaded: HashSet<String> = {
            let manager = self.plugin_manager.read().await.clone();
            manager
                .map(|m| m.registrations().iter().map(|r| r.name.clone()).collect())
                .unwrap_or_default()
        };
        let mut installed: Vec<Value> = Vec::new();
        for entry in PluginScan::scan_with_errors(&self.plugins_dir, &host_version) {
            match entry {
                ScanEntry::Discovered(plugin) => {
                    let is_loaded = loaded.contains(&plugin.name);
                    let error = if is_loaded {
                        Value::Null
                    } else {
                        let manager = { self.plugin_manager.read().await.clone() };
                        manager
                            .and_then(|m| m.last_error(&plugin.name))
                            .map(Value::String)
                            .unwrap_or(Value::Null)
                    };
                    installed.push(json!({
                        "name": plugin.name,
                        "version": plugin.version,
                        "description": plugin.manifest.description,
                        "path": plugin.dir.display().to_string(),
                        "status": if is_loaded { "loaded" } else { "error" },
                        "error": error,
                    }));
                }
                ScanEntry::Skipped { dir, reason } => {
                    if matches!(
                        reason,
                        ScanSkipReason::MissingManifest | ScanSkipReason::NotADirectory
                    ) {
                        continue;
                    }
                    installed.push(json!({
                        "name": dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        "version": Value::Null,
                        "description": Value::Null,
                        "path": dir.display().to_string(),
                        "status": "error",
                        "error": format!("{:?}", reason),
                    }));
                }
            }
        }
        Ok(json!({
            "success": true,
            "count": installed.len(),
            "installed": installed,
        }))
    }

    async fn tool_install_marketplace_plugin(&self, args: &Value) -> Result<Value, String> {
        let plugin_name = args
            .get("plugin_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: plugin_name".to_string())?
            .to_string();
        let version = args.get("version").and_then(|v| v.as_str()).map(|s| s.to_string());
        let url = args
            .get("marketplace_url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| self.marketplace_url.clone());
        let client = MarketplaceClient::new(url);
        let plugins = client.list_plugins().await.map_err(|e| e.to_string())?;
        let plugin = plugins
            .iter()
            .find(|p| {
                p.name == plugin_name
                    && version.as_deref().map(|v| p.version == v).unwrap_or(true)
            })
            .ok_or_else(|| format!("Plugin not found in marketplace: {}", plugin_name))?;
        let info = install_plugin(&client, plugin, &self.plugins_dir, true)
            .await
            .map_err(|e| e.to_string())?;
        self.refresh_plugins().await?;
        Ok(json!({
            "success": true,
            "plugin_name": plugin_name,
            "version": info.version,
            "message": format!("Plugin \"{}\" installed successfully.", plugin_name),
        }))
    }

    // ===================== Terminal tool =====================

    async fn tool_run_terminal_command(&self, args: &Value) -> Result<Value, String> {
        let command = args
            .get("command")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Missing required argument: command".to_string())?
            .trim()
            .to_string();
        if command.is_empty() {
            return Err("Command string cannot be empty".to_string());
        }
        if !(self.exec_policy.enabled && self.exec_policy.allow_shell) {
            return Err("Terminal tool requires --allow-exec and --allow-shell".to_string());
        }
        if !self.exec_policy.allowed_programs.is_empty() {
            if command
                .chars()
                .any(|c| c.is_control() || matches!(c, '|' | '&' | ';' | '<' | '>' | '$' | '`' | '(' | ')'))
            {
                return Err(
                    "Command contains shell metacharacters; use a direct executable invocation when --allow-exec-cmd is set."
                        .to_string(),
                );
            }
            let prog = command.split_whitespace().next().unwrap_or("");
            if !self
                .exec_policy
                .is_program_allowed(Path::new(prog))
            {
                return Err(format!("Program not allowed by --allow-exec-cmd: {}", prog));
            }
        }
        let cwd = match args.get("cwd").and_then(|v| v.as_str()) {
            Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
            _ => self.workspace_dir.clone().ok_or_else(|| {
                "No working directory specified (pass cwd or link a workspace).".to_string()
            })?,
        };
        if !cwd.exists() || !cwd.is_dir() {
            return Err(format!(
                "Working directory does not exist or is not a directory: {}",
                cwd.display()
            ));
        }
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(30)
            .clamp(1, 120);
        let stdin_value = args
            .get("stdin")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        #[cfg(windows)]
        let mut cmd = {
            let mut c = tokio::process::Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &command,
            ]);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(&command);
            c
        };
        cmd.current_dir(&cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            cmd.process_group(0);
        }
        if stdin_value.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let started = Instant::now();
        let mut child = cmd.spawn().map_err(|e| format!("Failed to spawn command: {}", e))?;
        if let Some(input) = stdin_value {
            if let Some(mut stdin) = child.stdin.take() {
                tokio::spawn(async move {
                    let _ = stdin.write_all(input.as_bytes()).await;
                });
            }
        }
        let child_pid = child.id();
        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();
        let mut stdout_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(pipe) = stdout_pipe.as_mut() {
                let _ = pipe.read_to_end(&mut buf).await;
            }
            buf
        });
        let mut stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(pipe) = stderr_pipe.as_mut() {
                let _ = pipe.read_to_end(&mut buf).await;
            }
            buf
        });
        let wait_result =
            tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait()).await;
        let (timed_out, exit_code) = match wait_result {
            Ok(Ok(status)) => (false, status.code()),
            Ok(Err(e)) => return Err(format!("Failed to wait for command: {}", e)),
            Err(_) => {
                #[cfg(unix)]
                if let Some(pid) = child_pid {
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &format!("-{}", pid)])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                let _ = child.kill().await;
                let _ = child.wait().await;
                (true, None)
            }
        };
        let pipe_wait = if timed_out {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(5)
        };
        let stdout_bytes = match tokio::time::timeout(pipe_wait, &mut stdout_task).await {
            Ok(Ok(buf)) => buf,
            _ => {
                stdout_task.abort();
                Vec::new()
            }
        };
        let stderr_bytes = match tokio::time::timeout(pipe_wait, &mut stderr_task).await {
            Ok(Ok(buf)) => buf,
            _ => {
                stderr_task.abort();
                Vec::new()
            }
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        Ok(json!({
            "command": command,
            "cwd": cwd.to_string_lossy().to_string(),
            "exit_code": exit_code,
            "stdout": truncate_output(&stdout_bytes),
            "stderr": truncate_output(&stderr_bytes),
            "timed_out": timed_out,
            "duration_ms": duration_ms,
        }))
    }
}

// ── Helpers ──────────────────────────────────────────────────────────

struct CollectingLogSender {
    errors: Arc<RwLock<Vec<String>>>,
}

#[async_trait]
impl LogSender for CollectingLogSender {
    async fn send(&self, event: LogEvent) -> Result<(), String> {
        if matches!(event.level, LogLevel::Error) {
            let mut errors = self.errors.write().await;
            errors.push(event.message);
            if errors.len() > 5 {
                let drain = errors.len() - 5;
                errors.drain(0..drain);
            }
        }
        Ok(())
    }
}

/// Extension trait to serialize `NodeData` in one expression.
trait PipeSerialize {
    fn pipe_serialize(self) -> Value;
}

impl PipeSerialize for NodeData {
    fn pipe_serialize(self) -> Value {
        serde_json::to_value(&self).unwrap_or(Value::Null)
    }
}

fn truncate_output(bytes: &[u8]) -> String {
    const MAX_BYTES: usize = 32 * 1024;
    if bytes.len() <= MAX_BYTES {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        let mut s = String::from_utf8_lossy(&bytes[..MAX_BYTES]).into_owned();
        s.push_str("\n\n...[output truncated due to 32KB size limit]");
        s
    }
}

fn error_code_str(code: &ErrorCode) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| format!("{:?}", code))
}

fn error_kind_str(kind: &flow_engine_core::error::ErrorKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| format!("{:?}", kind))
}

fn validation_to_value(validation: &ValidationResult) -> Value {
    let errors: Vec<Value> = validation
        .errors
        .iter()
        .map(|e| {
            json!({
                "code": error_code_str(&e.code),
                "message": e.message,
                "field": e.field,
            })
        })
        .collect();
    json!({
        "valid": validation.valid,
        "errors": errors,
        "warnings": validation.warnings,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn deep_merge(base: Value, over: &Value) -> Value {
    match (base, over) {
        (Value::Object(mut b), Value::Object(o)) => {
            for (k, v) in o {
                let merged = match b.remove(k) {
                    Some(cur) => deep_merge(cur, v),
                    None => v.clone(),
                };
                b.insert(k.clone(), merged);
            }
            Value::Object(b)
        }
        (_, o) => o.clone(),
    }
}

fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Normalize a `JSONPath` string (prefix with `$.` when missing).
pub fn normalize_json_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with('$') {
        return trimmed.to_string();
    }
    if trimmed.starts_with('[') || trimmed.starts_with('.') {
        return format!("${}", trimmed);
    }
    format!("$.{}", trimmed)
}

/// Resolve source/target port names with the same corrections as the GUI.
pub fn resolve_default_ports(
    source_type: &str,
    _target_type: &str,
    requested_source_port: Option<&str>,
    requested_target_port: Option<&str>,
) -> (String, String) {
    let target_port = match requested_target_port {
        Some(p) if !p.is_empty() && p != "default" => p.to_string(),
        _ => "in".to_string(),
    };
    let is_out_port_source = matches!(
        source_type,
        "entry" | "flow:sub" | "variable:extractor" | "proxy" | "sse:disconnect" | "graphql:disconnect"
    );
    let source_port = match requested_source_port {
        None | Some("") | Some("default") => {
            if is_out_port_source { "out" } else { "true" }.to_string()
        }
        Some("out") if !is_out_port_source => "true".to_string(),
        Some("true") if source_type == "flow:sub" => "out".to_string(),
        Some(p) => p.to_string(),
    };
    (source_port, target_port)
}

/// Whether a node type produces data (used for variable:extractor inference).
pub fn is_producer_node(node_type: &str) -> bool {
    !matches!(
        node_type,
        "entry" | "end" | "variable:extractor" | "assertion" | "conditional" | "proxy"
    )
}

/// Set a field inside a `NodeData` JSON representation and re-deserialize.
pub fn set_data_field(data: &mut NodeData, key: &str, value: Value) -> Result<(), String> {
    let mut v = serde_json::to_value(&*data).map_err(|e| e.to_string())?;
    if let Value::Object(obj) = &mut v {
        obj.insert(key.to_string(), value);
    }
    *data = serde_json::from_value(v).map_err(|e| e.to_string())?;
    Ok(())
}

/// Build typed node data from registry defaults + partial config + TS
/// normalization rules.
pub fn build_node_data(
    node_type: &str,
    partial: &Value,
    registry: &NodeRegistry,
) -> Result<NodeData, String> {
    let default_config = registry
        .get(node_type)
        .map(|p| p.default_config())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({ "type": node_type }));
    let partial_value = if partial.is_object() {
        partial.clone()
    } else {
        json!({})
    };
    let merged = deep_merge(default_config, &partial_value);
    let mut obj = merged.as_object().cloned().unwrap_or_default();
    obj.insert("type".to_string(), json!(node_type));

    match node_type {
        "http:request" => {
            let mut method = obj
                .get("method")
                .map(value_to_string)
                .unwrap_or_else(|| "get".to_string())
                .to_lowercase();
            if !matches!(
                method.as_str(),
                "get" | "post" | "put" | "delete" | "patch" | "head" | "options"
            ) {
                method = "get".to_string();
            }
            let body = match obj.get("body") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            let mut body_type = obj
                .get("body_type")
                .map(value_to_string)
                .unwrap_or_default();
            if body_type.is_empty() || body_type == "none" {
                body_type = if body.is_empty() {
                    "none".to_string()
                } else {
                    "body".to_string()
                };
            }
            let url = match obj.get("url") {
                Some(Value::String(s)) => s.clone(),
                _ => "https://httpbin.org/get".to_string(),
            };
            let headers = obj
                .get("headers")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let query_params = obj
                .get("query_params")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            let timeout_ms = obj
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .map(|v| json!(v))
                .unwrap_or_else(|| json!(30000));
            obj.insert("method".into(), json!(method));
            obj.insert("url".into(), json!(url));
            obj.insert("headers".into(), headers);
            obj.insert("query_params".into(), query_params);
            obj.insert("body_type".into(), json!(body_type));
            obj.insert("body".into(), json!(body));
            obj.insert("timeout_ms".into(), timeout_ms);
            if let Some(Value::Array(mappings)) = obj.get("output_mappings").cloned() {
                let mapped: Vec<Value> = mappings
                    .iter()
                    .map(|item| {
                        let src = ["source", "field", "path"]
                            .iter()
                            .find_map(|k| item.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                            .unwrap_or_default();
                        let tgt = ["target", "name", "var_name"]
                            .iter()
                            .find_map(|k| item.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                            .unwrap_or_default();
                        let mut m = Map::new();
                        m.insert("source".into(), json!(normalize_json_path(&src)));
                        m.insert("target".into(), json!(tgt));
                        if let Some(desc) = item.get("description").and_then(|v| v.as_str()) {
                            m.insert("description".into(), json!(desc));
                        }
                        Value::Object(m)
                    })
                    .collect();
                obj.insert("output_mappings".into(), Value::Array(mapped));
            }
        }
        "conditional" => {
            let advanced = obj
                .get("advanced_expression")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty());
            if let Some(expr) = advanced {
                obj.insert("condition_type".into(), json!("advanced"));
                obj.insert("advanced_expression".into(), json!(expr));
                obj.insert("field_path".into(), json!(""));
                obj.insert("operator".into(), json!("equal"));
                obj.insert("expected_value".into(), json!(""));
            } else {
                let mut field_path = obj
                    .get("field_path")
                    .map(value_to_string)
                    .unwrap_or_default();
                let mut operator = obj
                    .get("operator")
                    .map(value_to_string)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "equal".to_string());
                let mut expected = obj.get("expected_value").cloned().unwrap_or_else(|| json!(""));
                if field_path.is_empty() {
                    if let Some(first) = obj
                        .get("conditions")
                        .and_then(|v| v.as_array())
                        .and_then(|a| a.first())
                        .cloned()
                    {
                        field_path = ["field", "field_path", "path"]
                            .iter()
                            .find_map(|k| first.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                            .unwrap_or_default();
                        operator = first
                            .get("operator")
                            .map(value_to_string)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "equal".to_string());
                        expected = first
                            .get("value")
                            .cloned()
                            .or_else(|| first.get("expected_value").cloned())
                            .unwrap_or_else(|| json!(""));
                    }
                }
                let ct = obj
                    .get("condition_type")
                    .map(value_to_string)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "simple".to_string());
                obj.insert("condition_type".into(), json!(ct));
                obj.insert("field_path".into(), json!(field_path));
                obj.insert("operator".into(), json!(operator));
                obj.insert("expected_value".into(), expected);
            }
        }
        "assertion" => {
            let on_failure = match obj.get("on_failure").map(value_to_string) {
                Some(v) if !v.is_empty() && v != "abort" => v,
                _ => "route_false".to_string(),
            };
            let raw_assertions: Vec<Value> = match obj.get("assertions").and_then(|v| v.as_array()) {
                Some(a) if !a.is_empty() => a.clone(),
                _ => {
                    let alt = ["rules", "items"]
                        .iter()
                        .find_map(|k| {
                            obj.get(*k)
                                .and_then(|v| v.as_array())
                                .filter(|a| !a.is_empty())
                                .cloned()
                        })
                        .unwrap_or_default();
                    alt
                }
            };
            let ts = now_ms();
            let assertions: Vec<Value> = raw_assertions
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    let id = item
                        .get("id")
                        .filter(|v| !v.is_null() && !value_to_string(v).is_empty())
                        .map(value_to_string)
                        .unwrap_or_else(|| format!("assert_{}_{}", idx + 1, ts));
                    let target = ["target", "field", "path"]
                        .iter()
                        .find_map(|k| item.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "status_code".to_string());
                    let operator = item
                        .get("operator")
                        .map(value_to_string)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "equal".to_string());
                    let expected = item
                        .get("expected")
                        .cloned()
                        .or_else(|| item.get("value").cloned())
                        .unwrap_or_else(|| json!(200));
                    let enabled = item.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                    let mut m = Map::new();
                    m.insert("id".into(), json!(id));
                    if let Some(desc) = item.get("description").and_then(|v| v.as_str()) {
                        m.insert("description".into(), json!(desc));
                    }
                    m.insert("target".into(), json!(target));
                    m.insert("operator".into(), json!(operator));
                    m.insert("expected".into(), expected);
                    m.insert("enabled".into(), json!(enabled));
                    Value::Object(m)
                })
                .collect();
            let mode = if obj.get("mode").and_then(|v| v.as_str()) == Some("any") {
                "any"
            } else {
                "all"
            };
            let continue_on_failure = obj
                .get("continue_on_failure")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            obj.insert("mode".into(), json!(mode));
            obj.insert("on_failure".into(), json!(on_failure));
            obj.insert("continue_on_failure".into(), json!(continue_on_failure));
            obj.insert("assertions".into(), Value::Array(assertions));
        }
        "variable:extractor" => {
            let raw_mappings: Vec<Value> = match obj.get("output_mappings").and_then(|v| v.as_array()) {
                Some(a) if !a.is_empty() => a.clone(),
                _ => ["extractions", "variables", "mappings"]
                    .iter()
                    .find_map(|k| {
                        obj.get(*k)
                            .and_then(|v| v.as_array())
                            .filter(|a| !a.is_empty())
                            .cloned()
                    })
                    .unwrap_or_default(),
            };
            let mappings: Vec<Value> = raw_mappings
                .iter()
                .map(|item| {
                    let src = ["source", "field", "path"]
                        .iter()
                        .find_map(|k| item.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                        .unwrap_or_default();
                    let tgt = ["target", "name", "var_name"]
                        .iter()
                        .find_map(|k| item.get(*k).filter(|v| !v.is_null()).map(value_to_string))
                        .unwrap_or_default();
                    let mut m = Map::new();
                    m.insert("source".into(), json!(normalize_json_path(&src)));
                    m.insert("target".into(), json!(tgt));
                    if let Some(desc) = item.get("description").and_then(|v| v.as_str()) {
                        m.insert("description".into(), json!(desc));
                    }
                    Value::Object(m)
                })
                .collect();
            let source_node_id = ["source_node_id", "source_node", "data_source"]
                .iter()
                .find_map(|k| {
                    obj.get(*k)
                        .map(value_to_string)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
            obj.insert("output_mappings".into(), Value::Array(mappings));
            match source_node_id {
                Some(id) => {
                    obj.insert("source_node_id".into(), json!(id));
                }
                None => {
                    obj.remove("source_node_id");
                }
            }
        }
        "script" => {
            let script = obj
                .get("script")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    "// JavaScript Execution Sandbox\nconsole.log(\"Running script step\");\n"
                        .to_string()
                });
            obj.insert("script".into(), json!(script));
        }
        "flow:sub" => {
            let target_flow_id = obj
                .get("target_flow_id")
                .filter(|v| !v.is_null() && value_to_string(v) != "null")
                .map(value_to_string)
                .filter(|s| !s.is_empty());
            let target_flow_path = obj
                .get("target_flow_path")
                .filter(|v| !v.is_null())
                .map(value_to_string)
                .filter(|s| !s.is_empty());
            match target_flow_id {
                Some(v) => {
                    obj.insert("target_flow_id".into(), json!(v));
                }
                None => {
                    obj.remove("target_flow_id");
                }
            }
            match target_flow_path {
                Some(v) => {
                    obj.insert("target_flow_path".into(), json!(v));
                }
                None => {
                    obj.remove("target_flow_path");
                }
            }
            let inherit = obj
                .get("inherit_all_variables")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let export = obj
                .get("export_all_variables")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let variable_mappings = obj
                .get("variable_mappings")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let output_mappings = obj
                .get("output_mappings")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            obj.insert("inherit_all_variables".into(), json!(inherit));
            obj.insert("export_all_variables".into(), json!(export));
            obj.insert("variable_mappings".into(), Value::Array(variable_mappings));
            obj.insert("output_mappings".into(), Value::Array(output_mappings));
        }
        "entry" => return Ok(NodeData::Entry(EntryConfig::default())),
        "end" => return Ok(NodeData::End(flow_engine_core::node_config::EndConfig)),
        _ => {}
    }

    let value = Value::Object(obj);
    serde_json::from_value::<NodeData>(value).map_err(|e| {
        format!(
            "Invalid configuration for node type {}: {}",
            node_type, e
        )
    })
}

/// Deterministic layered layout: Kahn topological layers, sorted by node name
/// within each layer.
pub fn apply_layered_layout(flow: &mut Flow) {
    if flow.nodes.is_empty() {
        return;
    }
    let uuids: HashSet<String> = flow.nodes.iter().map(|n| n.uuid.clone()).collect();
    let mut indegree: HashMap<String, usize> = flow
        .nodes
        .iter()
        .map(|n| (n.uuid.clone(), 0usize))
        .collect();
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    for conn in &flow.connections {
        if uuids.contains(&conn.source_node_uuid) && uuids.contains(&conn.target_node_uuid) {
            adjacency
                .entry(conn.source_node_uuid.clone())
                .or_default()
                .push(conn.target_node_uuid.clone());
            if let Some(d) = indegree.get_mut(&conn.target_node_uuid) {
                *d += 1;
            }
        }
    }
    let mut ready: BTreeSet<(String, String)> = BTreeSet::new();
    for node in &flow.nodes {
        if indegree.get(&node.uuid).copied().unwrap_or(0) == 0 {
            ready.insert((node.name.clone(), node.uuid.clone()));
        }
    }
    let mut layers: HashMap<String, i64> = HashMap::new();
    while let Some((_, uuid)) = ready.iter().next().cloned() {
        ready.remove(&(flow.nodes.iter().find(|n| n.uuid == uuid).map(|n| n.name.clone()).unwrap_or_default(), uuid.clone()));
        let current_layer = *layers.get(&uuid).unwrap_or(&0);
        if let Some(targets) = adjacency.get(&uuid) {
            for target in targets {
                let entry = layers.entry(target.clone()).or_insert(0);
                if *entry < current_layer + 1 {
                    *entry = current_layer + 1;
                }
                if let Some(d) = indegree.get_mut(target) {
                    if *d > 0 {
                        *d -= 1;
                    }
                    if *d == 0 {
                        let name = flow
                            .nodes
                            .iter()
                            .find(|n| &n.uuid == target)
                            .map(|n| n.name.clone())
                            .unwrap_or_default();
                        ready.insert((name, target.clone()));
                    }
                }
            }
        }
    }
    let mut groups: BTreeMap<i64, Vec<(String, String)>> = BTreeMap::new();
    for node in &flow.nodes {
        let layer = *layers.get(&node.uuid).unwrap_or(&0);
        groups
            .entry(layer)
            .or_default()
            .push((node.name.clone(), node.uuid.clone()));
    }
    for (layer, mut entries) in groups {
        entries.sort();
        for (row, (_, uuid)) in entries.iter().enumerate() {
            if let Some(node) = flow.nodes.iter_mut().find(|n| &n.uuid == uuid) {
                node.position = NodePosition {
                    x: 100.0 + layer as f64 * 280.0,
                    y: 140.0 + row as f64 * 140.0,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_json_path_prefixes() {
        assert_eq!(normalize_json_path("body.data.token"), "$.body.data.token");
        assert_eq!(normalize_json_path("$.body.data"), "$.body.data");
        assert_eq!(normalize_json_path("[0].id"), "$[0].id");
        assert_eq!(normalize_json_path(".status"), "$.status");
        assert_eq!(normalize_json_path(""), "");
    }

    #[test]
    fn resolve_ports_corrections() {
        assert_eq!(
            resolve_default_ports("entry", "http:request", None, None),
            ("out".to_string(), "in".to_string())
        );
        assert_eq!(
            resolve_default_ports("http:request", "script", Some("out"), Some("default")),
            ("true".to_string(), "in".to_string())
        );
        assert_eq!(
            resolve_default_ports("flow:sub", "assertion", Some("true"), None),
            ("out".to_string(), "in".to_string())
        );
        assert_eq!(
            resolve_default_ports("http:request", "assertion", Some("false"), Some("in")),
            ("false".to_string(), "in".to_string())
        );
    }

    #[test]
    fn layered_layout_orders_nodes() {
        let mut flow = Flow {
            uuid: "f".into(),
            name: "f".into(),
            description: None,
            initial_variables: None,
            setup: None,
            nodes: vec![
                Node {
                    uuid: "b".into(),
                    node_type: "end".into(),
                    name: "B".into(),
                    position: NodePosition { x: 0.0, y: 0.0 },
                    data: NodeData::End(flow_engine_core::node_config::EndConfig),
                    ports: None,
                    has_breakpoint: None,
                    on_error: None,
                },
                Node {
                    uuid: "a".into(),
                    node_type: "entry".into(),
                    name: "A".into(),
                    position: NodePosition { x: 0.0, y: 0.0 },
                    data: NodeData::Entry(EntryConfig::default()),
                    ports: None,
                    has_breakpoint: None,
                    on_error: None,
                },
            ],
            connections: vec![Connection {
                id: "c".into(),
                source_node_uuid: "a".into(),
                source_port_id: "out".into(),
                target_node_uuid: "b".into(),
                target_port_id: "in".into(),
            }],
            teardown: None,
        };
        apply_layered_layout(&mut flow);
        let a = flow.nodes.iter().find(|n| n.uuid == "a").unwrap_or_else(|| panic!());
        let b = flow.nodes.iter().find(|n| n.uuid == "b").unwrap_or_else(|| panic!());
        assert_eq!((a.position.x, a.position.y), (100.0, 140.0));
        assert_eq!((b.position.x, b.position.y), (380.0, 140.0));
    }

    #[test]
    fn is_safe_terminal_reused_for_approval() {
        assert!(crate::approval::is_safe_terminal_command("git status"));
    }

    #[test]
    fn build_node_data_normalizes_http() {
        let registry = flow_engine_executor::default_registry::default_registry();
        let data = build_node_data(
            "http:request",
            &json!({"method": "POST", "url": "https://x", "body": "{\"a\":1}"}),
            &registry,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        match data {
            NodeData::Http(cfg) => {
                assert_eq!(cfg.method, flow_engine_core::node_config::HttpMethod::Post);
                assert_eq!(cfg.url, "https://x");
            }
            other => panic!("expected Http, got {:?}", other),
        }
    }
}
