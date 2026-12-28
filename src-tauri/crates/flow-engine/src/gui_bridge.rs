//! GUI 本地实例通信桥梁（CLI / MCP 宿主侧）
//!
//! 检测正在运行的 MPE GUI 实例（`gui-instance.json` + loopback `/health` 探针），
//! 向 GUI 的 loopback HTTP 服务派发事件与工具调用；GUI 未运行时静默丢弃或不发送。
//! GUI 侧监听实现位于 app crate 的 `gui_ipc` 模块。

use crate::execution_event::ExecutionEvent;
use crate::traits::ExecutionEventSender;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// GUI 实例运行时信息
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GuiInstanceInfo {
    /// 进程 PID
    pub pid: u32,
    /// 监听端口
    pub port: u16,
    /// 认证 Token
    pub auth_token: String,
    /// 应用版本
    pub version: String,
}

/// 获取 GUI 实例元数据文件路径
pub fn get_gui_instance_path() -> PathBuf {
    if let Ok(dir) = std::env::var("MPE_HOME") {
        return PathBuf::from(dir).join("gui-instance.json");
    }
    if cfg!(target_os = "windows") {
        if let Ok(app_data) = std::env::var("APPDATA") {
            return PathBuf::from(app_data)
                .join("mpe")
                .join("gui-instance.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".mpe").join("gui-instance.json");
    }
    PathBuf::from(".mpe").join("gui-instance.json")
}

/// 探测当前是否有存活运行的 GUI 实例
///
/// 读取元数据文件并通过 HTTP `/health` 端点发送带 Token 的探针验证。
/// 若进程已退出或端口无响应，自动清理过期的元数据文件并返回 `None`。
pub async fn find_running_gui() -> Option<GuiInstanceInfo> {
    let path = get_gui_instance_path();
    let content = std::fs::read_to_string(&path).ok()?;
    let info: GuiInstanceInfo = serde_json::from_str(&content).ok()?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(800))
        .build()
        .ok()?;

    let health_url = format!("http://127.0.0.1:{}/health", info.port);
    let res = client
        .get(&health_url)
        .header("Authorization", format!("Bearer {}", info.auth_token))
        .send()
        .await;

    match res {
        Ok(resp) if resp.status().is_success() => Some(info),
        _ => {
            // 实例无响应，清理过期文件
            let _ = std::fs::remove_file(&path);
            None
        }
    }
}

/// 向运行中的 GUI 实例 POST JSON 并解析 JSON 响应（空响应体返回 `Value::Null`）
pub async fn send_post_json(
    info: &GuiInstanceInfo,
    path: &str,
    body: &serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;

    let url = format!("http://127.0.0.1:{}{}", info.port, path);
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", info.auth_token))
        .json(body)
        .send()
        .await
        .map_err(|e| format!("Failed to send request to GUI: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        return Err(format!("GUI returned error status {status}: {text}"));
    }

    let text = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read GUI response: {e}"))?;
    if text.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| format!("Invalid JSON response from GUI: {e}"))
}

// ── 外部运行事件（CLI run / MCP 工具执行 → GUI 只读展示） ───────────────

/// 外部运行来源
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExternalRunSource {
    /// `mpe run`
    Cli,
    /// MCP 流程工具执行
    Mcp,
}

/// 精简外部运行事件（不携带完整执行报告与节点输出，避免大体积载荷）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExternalRunEvent {
    /// 流程开始执行
    FlowStarted {
        /// 运行 ID
        run_id: String,
        /// 事件来源
        source: ExternalRunSource,
        /// 流程文件路径（可选）
        flow_file: Option<String>,
        /// 流程 UUID
        flow_uuid: String,
        /// 流程名称
        flow_name: String,
        /// 总节点数
        total_nodes: u32,
    },
    /// 节点开始执行
    NodeStarted {
        /// 运行 ID
        run_id: String,
        /// 节点 UUID
        node_uuid: String,
        /// 节点名称
        node_name: String,
        /// 节点类型
        node_type: String,
        /// 所属子流程调用节点 UUID
        parent_node_uuid: Option<String>,
    },
    /// 节点执行完成
    NodeCompleted {
        /// 运行 ID
        run_id: String,
        /// 节点 UUID
        node_uuid: String,
        /// 状态（小写：success/failed/skipped/cancelled）
        status: String,
        /// 耗时（毫秒）
        duration_ms: u64,
        /// 所属子流程调用节点 UUID
        parent_node_uuid: Option<String>,
    },
    /// 流程执行完成
    FlowCompleted {
        /// 运行 ID
        run_id: String,
        /// 流程 UUID
        flow_uuid: String,
        /// 状态（小写）
        status: String,
        /// 耗时（毫秒）
        duration_ms: u64,
        /// 已完成节点数
        completed_nodes: u32,
        /// 流程级错误消息
        error: Option<String>,
    },
    /// 流程被取消
    FlowCancelled {
        /// 运行 ID
        run_id: String,
        /// 取消原因
        reason: String,
    },
    /// 单次工具调用摘要（无节点级事件时使用）
    Summary {
        /// 运行 ID
        run_id: String,
        /// 事件来源
        source: ExternalRunSource,
        /// 流程文件路径
        flow_file: Option<String>,
        /// MCP 工具名
        tool_name: Option<String>,
        /// 是否成功
        success: bool,
        /// 耗时（毫秒）
        duration_ms: u64,
        /// 错误消息
        error: Option<String>,
    },
}

/// 将引擎 `ExecutionEvent` 投影为线协议精简事件
///
/// 与展示无关的事件（`LoopIteration` / `PluginEvent`）返回空；`Batch` 递归展开。
pub fn project_execution_event(
    run_id: &str,
    source: ExternalRunSource,
    flow_file: Option<&str>,
    event: &ExecutionEvent,
) -> Vec<ExternalRunEvent> {
    match event {
        ExecutionEvent::FlowStarted {
            flow_uuid,
            flow_name,
            total_nodes,
            ..
        } => vec![ExternalRunEvent::FlowStarted {
            run_id: run_id.to_string(),
            source,
            flow_file: flow_file.map(|s| s.to_string()),
            flow_uuid: flow_uuid.clone(),
            flow_name: flow_name.clone(),
            total_nodes: *total_nodes,
        }],
        ExecutionEvent::NodeStarted {
            node_uuid,
            node_name,
            node_type,
            parent_node_uuid,
        } => vec![ExternalRunEvent::NodeStarted {
            run_id: run_id.to_string(),
            node_uuid: node_uuid.clone(),
            node_name: node_name.clone(),
            node_type: node_type.clone(),
            parent_node_uuid: parent_node_uuid.clone(),
        }],
        ExecutionEvent::NodeCompleted {
            report,
            parent_node_uuid,
        } => vec![ExternalRunEvent::NodeCompleted {
            run_id: run_id.to_string(),
            node_uuid: report.node_uuid.clone(),
            status: report.status.to_string(),
            duration_ms: report.duration_ms,
            parent_node_uuid: parent_node_uuid.clone(),
        }],
        ExecutionEvent::FlowCompleted { report, .. } => {
            vec![ExternalRunEvent::FlowCompleted {
                run_id: run_id.to_string(),
                flow_uuid: report.flow_uuid.clone(),
                status: report.status.to_string(),
                duration_ms: report.duration_ms,
                completed_nodes: report.node_reports.len() as u32,
                error: report.flow_error.as_ref().map(|e| e.message.clone()),
            }]
        }
        ExecutionEvent::FlowCancelled { reason, .. } => vec![ExternalRunEvent::FlowCancelled {
            run_id: run_id.to_string(),
            reason: reason.clone(),
        }],
        ExecutionEvent::Batch(events) => events
            .iter()
            .flat_map(|e| project_execution_event(run_id, source, flow_file, e))
            .collect(),
        ExecutionEvent::LoopIteration { .. } | ExecutionEvent::PluginEvent { .. } => Vec::new(),
    }
}

const RUN_EVENT_QUEUE_CAPACITY: usize = 512;

enum RunEventMessage {
    Event(ExternalRunEvent),
    Flush(tokio::sync::oneshot::Sender<()>),
}

/// 外部运行事件转发句柄：既是 `ExecutionEventSender`，也可在进程退出前 flush
#[derive(Clone)]
pub struct LoopbackReporter {
    tx: tokio::sync::mpsc::Sender<RunEventMessage>,
    run_id: String,
    source: ExternalRunSource,
    flow_file: Option<String>,
}

impl LoopbackReporter {
    /// 取可挂到 `FlowExecutor` 上的 `ExecutionEventSender`
    pub fn sender(&self) -> Arc<dyn ExecutionEventSender> {
        Arc::new(self.clone())
    }

    /// 等待此前入队的事件发送完成（最多 `timeout`）
    ///
    /// 进程退出前调用（CLI run / MCP 工具返回前），避免队列中尚未 POST 的尾部事件丢失。
    pub async fn flush(&self, timeout: Duration) {
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        if tokio::time::timeout(timeout, self.tx.send(RunEventMessage::Flush(done_tx)))
            .await
            .is_err()
        {
            return;
        }
        let _ = tokio::time::timeout(timeout, done_rx).await;
    }
}

impl ExecutionEventSender for LoopbackReporter {
    fn send_event(&self, event: ExecutionEvent) -> Result<(), String> {
        for ev in project_execution_event(
            &self.run_id,
            self.source,
            self.flow_file.as_deref(),
            &event,
        ) {
            // 队列满 / worker 退出 → 丢弃该事件，绝不阻塞流程执行
            let _ = self.tx.try_send(RunEventMessage::Event(ev));
        }
        Ok(())
    }
}

async fn run_event_worker(
    mut rx: tokio::sync::mpsc::Receiver<RunEventMessage>,
    mut cached_gui: Option<GuiInstanceInfo>,
) {
    while let Some(msg) = rx.recv().await {
        match msg {
            RunEventMessage::Flush(done) => {
                let _ = done.send(());
            }
            RunEventMessage::Event(ev) => {
                if cached_gui.is_none() {
                    cached_gui = find_running_gui().await;
                }
                let Some(info) = cached_gui.clone() else {
                    continue;
                };
                let Ok(body) = serde_json::to_value(&ev) else {
                    continue;
                };
                if send_post_json(
                    &info,
                    "/external-run-events",
                    &body,
                    Duration::from_millis(500),
                )
                .await
                .is_err()
                {
                    // GUI 已关闭或端口失效：下一事件重新探测
                    cached_gui = None;
                }
            }
        }
    }
}

/// 启动外部运行事件转发 worker，返回可 flush 的转发句柄
///
/// 必须在 tokio runtime 内调用。事件经有界队列（512）异步发送；队列满或 GUI
/// 不可用时直接丢弃，不阻塞执行。调用方在退出前应 `flush` 以免丢失尾部事件。
pub fn spawn_loopback_run_reporter(
    run_id: String,
    source: ExternalRunSource,
    flow_file: Option<String>,
) -> LoopbackReporter {
    let (tx, rx) = tokio::sync::mpsc::channel(RUN_EVENT_QUEUE_CAPACITY);
    tokio::spawn(run_event_worker(rx, None));
    LoopbackReporter {
        tx,
        run_id,
        source,
        flow_file,
    }
}

// ── GUI 工具调用桥（请求/响应） ─────────────────────────────────────────

/// 外部工具调用请求（POST `/tool-call`）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallRequest {
    /// 目标流程 UUID（GUI 会先打开该流程）
    pub flow_uuid: Option<String>,
    /// 调用方解析到的流程目录（GUI 用于同目录校验）
    pub flows_dir: Option<String>,
    /// copilot 工具名
    pub tool: String,
    /// 工具参数
    pub arguments: serde_json::Value,
}

/// 外部工具调用结果
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallOutcome {
    /// 是否成功
    pub ok: bool,
    /// 工具返回值（成功时）
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    /// 错误消息（失败时）
    #[serde(default)]
    pub error: Option<String>,
}

/// 向运行中的 GUI 发起一次工具调用（等待 GUI 前端执行完成，客户端超时 35s）
pub async fn send_tool_call(
    info: &GuiInstanceInfo,
    req: &ToolCallRequest,
) -> Result<ToolCallOutcome, String> {
    let body = serde_json::to_value(req).map_err(|e| format!("Failed to serialize tool call: {e}"))?;
    let value = send_post_json(info, "/tool-call", &body, Duration::from_secs(35)).await?;
    serde_json::from_value::<ToolCallOutcome>(value)
        .map_err(|e| format!("Invalid tool-call response from GUI: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_event::ExecutionEvent;
    use crate::report::{ExecutionStatus, FlowExecutionReport, NodeExecutionReport};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn init_crypto() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    }

    fn mock_info(port: u16) -> GuiInstanceInfo {
        GuiInstanceInfo {
            pid: std::process::id(),
            port,
            auth_token: "test-token".to_string(),
            version: "0.0.0".to_string(),
        }
    }

    /// 极简 HTTP 服务器：读完整请求（含 Content-Length body），回固定 JSON。
    async fn spawn_mock_gui(
        expected_path_prefix: &'static str,
        response_body: &'static str,
    ) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let port = listener.local_addr().expect("local addr").port();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut content_length = 0usize;
            let mut header_end = None;
            loop {
                let n = socket.read(&mut buf).await.expect("read");
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        for line in head.lines() {
                            let lower = line.to_lowercase();
                            if let Some(v) = lower.strip_prefix("content-length:") {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if raw.len() >= end + content_length {
                        break;
                    }
                }
            }
            let request_text = String::from_utf8_lossy(&raw).to_string();
            assert!(
                request_text.starts_with(&format!("POST {expected_path_prefix} ")),
                "unexpected request line: {request_text}"
            );
            assert!(
                request_text.contains("Bearer test-token"),
                "missing bearer token: {request_text}"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            socket
                .write_all(resp.as_bytes())
                .await
                .expect("write response");
            request_text
        });
        (port, handle)
    }

    #[test]
    fn project_flow_started_to_external_event() {
        let event = ExecutionEvent::FlowStarted {
            flow_uuid: "f-1".to_string(),
            flow_name: "Flow One".to_string(),
            total_nodes: 3,
            parent_node_uuid: None,
        };
        let projected = project_execution_event(
            "run-1",
            ExternalRunSource::Cli,
            Some("/tmp/f.mpf"),
            &event,
        );
        assert_eq!(
            projected,
            vec![ExternalRunEvent::FlowStarted {
                run_id: "run-1".to_string(),
                source: ExternalRunSource::Cli,
                flow_file: Some("/tmp/f.mpf".to_string()),
                flow_uuid: "f-1".to_string(),
                flow_name: "Flow One".to_string(),
                total_nodes: 3,
            }]
        );
    }

    #[test]
    fn project_node_events_and_ignore_noise() {
        let started = ExecutionEvent::NodeStarted {
            node_uuid: "n-1".to_string(),
            node_name: "Node One".to_string(),
            node_type: "http:request".to_string(),
            parent_node_uuid: Some("sub-1".to_string()),
        };
        assert_eq!(
            project_execution_event("r", ExternalRunSource::Mcp, None, &started),
            vec![ExternalRunEvent::NodeStarted {
                run_id: "r".to_string(),
                node_uuid: "n-1".to_string(),
                node_name: "Node One".to_string(),
                node_type: "http:request".to_string(),
                parent_node_uuid: Some("sub-1".to_string()),
            }]
        );

        let report = NodeExecutionReport {
            node_uuid: "n-1".to_string(),
            node_type: "http:request".to_string(),
            node_name: "Node One".to_string(),
            status: ExecutionStatus::Success,
            duration_ms: 7,
            ..Default::default()
        };
        let completed = ExecutionEvent::NodeCompleted {
            report: Box::new(report),
            parent_node_uuid: None,
        };
        match project_execution_event("r", ExternalRunSource::Mcp, None, &completed).as_slice() {
            [ExternalRunEvent::NodeCompleted {
                node_uuid, status, ..
            }] => {
                assert_eq!(node_uuid, "n-1");
                assert_eq!(status, "success");
            }
            other => panic!("unexpected projection: {other:?}"),
        }

        let plugin = ExecutionEvent::PluginEvent {
            flow_uuid: "f".to_string(),
            node_uuid: "n".to_string(),
            node_type: "plugin:x".to_string(),
            event_type: "log".to_string(),
            data: json!({}),
            timestamp: "0".to_string(),
        };
        assert!(project_execution_event("r", ExternalRunSource::Cli, None, &plugin).is_empty());
    }

    #[test]
    fn project_flow_completed_with_error_and_batch() {
        let report = FlowExecutionReport {
            flow_uuid: "f-1".to_string(),
            flow_name: "Flow One".to_string(),
            status: ExecutionStatus::Failed,
            duration_ms: 42,
            ..Default::default()
        };
        let batch = ExecutionEvent::Batch(vec![
            ExecutionEvent::FlowCompleted {
                report: Box::new(report),
                parent_node_uuid: None,
            },
            ExecutionEvent::FlowCancelled {
                flow_uuid: "f-1".to_string(),
                reason: "user".to_string(),
                parent_node_uuid: None,
            },
        ]);
        let projected =
            project_execution_event("run-2", ExternalRunSource::Cli, Some("/f.mpf"), &batch);
        assert_eq!(projected.len(), 2);
        match &projected[0] {
            ExternalRunEvent::FlowCompleted {
                run_id,
                status,
                duration_ms,
                completed_nodes,
                ..
            } => {
                assert_eq!(run_id, "run-2");
                assert_eq!(status, "failed");
                assert_eq!(*duration_ms, 42);
                assert_eq!(*completed_nodes, 0);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(
            projected[1],
            ExternalRunEvent::FlowCancelled { ref reason, .. } if reason == "user"
        ));
    }

    #[test]
    fn external_run_event_serde_shape() {
        let ev = ExternalRunEvent::NodeCompleted {
            run_id: "r1".to_string(),
            node_uuid: "n1".to_string(),
            status: "success".to_string(),
            duration_ms: 5,
            parent_node_uuid: None,
        };
        let value = serde_json::to_value(&ev).expect("serialize");
        assert_eq!(value["kind"], "nodeCompleted");
        assert_eq!(value["runId"], "r1");
        assert_eq!(value["nodeUuid"], "n1");
        assert_eq!(value["durationMs"], 5);
        assert!(value.get("parentNodeUuid").is_some());

        let started = ExternalRunEvent::FlowStarted {
            run_id: "r1".to_string(),
            source: ExternalRunSource::Mcp,
            flow_file: None,
            flow_uuid: "f".to_string(),
            flow_name: "F".to_string(),
            total_nodes: 1,
        };
        let value = serde_json::to_value(&started).expect("serialize");
        assert_eq!(value["kind"], "flowStarted");
        assert_eq!(value["source"], "mcp");
        assert_eq!(value["flowUuid"], "f");
        assert_eq!(value["totalNodes"], 1);
    }

    #[tokio::test]
    async fn send_post_json_posts_body_and_parses_response() {
        init_crypto();
        let (port, handle) = spawn_mock_gui("/external-run-events", r#"{"status":"ok"}"#).await;
        let info = mock_info(port);
        let value = send_post_json(
            &info,
            "/external-run-events",
            &json!({"kind":"summary"}),
            Duration::from_secs(2),
        )
        .await
        .expect("send should succeed");
        assert_eq!(value["status"], "ok");
        let request_text = handle.await.expect("mock server");
        assert!(request_text.contains("\"kind\":\"summary\""), "{request_text}");
    }

    #[tokio::test]
    async fn send_tool_call_round_trip() {
        init_crypto();
        let (port, handle) = spawn_mock_gui(
            "/tool-call",
            r#"{"ok":true,"result":{"success":true},"error":null}"#,
        )
        .await;
        let info = mock_info(port);
        let req = ToolCallRequest {
            flow_uuid: Some("flow-1".to_string()),
            flows_dir: Some("/tmp/flows".to_string()),
            tool: "add_node".to_string(),
            arguments: json!({"type":"script","name":"S"}),
        };
        let outcome = send_tool_call(&info, &req).await.expect("call should succeed");
        assert!(outcome.ok);
        assert_eq!(
            outcome.result,
            Some(json!({"success": true}))
        );
        let request_text = handle.await.expect("mock server");
        assert!(request_text.contains("\"flowUuid\":\"flow-1\""), "{request_text}");
        assert!(request_text.contains("\"tool\":\"add_node\""), "{request_text}");
    }

    #[tokio::test]
    async fn reporter_drops_events_when_no_gui() {
        // 隔离 GUI 元数据目录，避免命中机器上真实运行的 GUI
        let home = tempfile::tempdir().expect("tempdir");
        let prev_home = std::env::var_os("MPE_HOME");
        std::env::set_var("MPE_HOME", home.path());

        // 无 GUI 元数据文件：worker 丢弃事件且不挂起/不阻塞 send_event
        let reporter = spawn_loopback_run_reporter(
            "run-x".to_string(),
            ExternalRunSource::Cli,
            Some("/tmp/x.mpf".to_string()),
        );
        let event = ExecutionEvent::FlowStarted {
            flow_uuid: "f".to_string(),
            flow_name: "F".to_string(),
            total_nodes: 1,
            parent_node_uuid: None,
        };
        assert!(reporter.send_event(event).is_ok());
        reporter.flush(Duration::from_millis(500)).await;

        match prev_home {
            Some(value) => std::env::set_var("MPE_HOME", value),
            None => std::env::remove_var("MPE_HOME"),
        }
    }
}
