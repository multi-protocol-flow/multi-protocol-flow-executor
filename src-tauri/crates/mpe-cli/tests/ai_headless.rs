//! `mpe ai` headless integration tests against a local mock OpenAI SSE server.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use flow_engine::exec::ExecPolicy;
use flow_engine::registry::NodeRegistry;
use flow_engine::validator::FlowValidator;
use mpe_cli::cli::ai::{execute, run_headless, AiArgs};
use mpe_cli::cli::CliError;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

struct TestEnv {
    _tmp: TempDir,
    workspace: PathBuf,
    flow_path: PathBuf,
}

fn write_flow_fixture(path: &Path) {
    let flow = json!({
        "_version": 1,
        "flow": {
            "uuid": "flow-ai-test",
            "name": "AI Test",
            "initial_variables": {},
            "nodes": [
                {
                    "uuid": "entry-1",
                    "type": "entry",
                    "name": "ENTRY",
                    "position": {"x": 100, "y": 150},
                    "data": {"type": "entry"}
                }
            ],
            "connections": []
        }
    });
    std::fs::write(path, serde_json::to_string(&flow).unwrap_or_else(|e| panic!("{e}")))
        .unwrap_or_else(|e| panic!("{e}"));
}

fn setup_env() -> TestEnv {
    for var in [
        "MPE_CONFIG",
        "MPE_HOME",
        "MPE_FLOWS_DIR",
        "MPE_REPORTS_DIR",
        "MPE_PLUGIN_DIR",
        "MPE_ENVIRONMENTS_DIR",
        "MPE_AI_BASE_URL",
        "MPE_AI_API_KEY",
        "MPE_AI_MODEL",
        "MPE_AI_TEMPERATURE",
        "MPE_AI_MAX_TOKENS",
        "MPE_AI_MAX_ITERATIONS",
        "MPE_PLUGIN_REGISTRY",
    ] {
        std::env::remove_var(var);
    }
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let flows = tmp.path().join("flows");
    let reports = tmp.path().join("reports");
    let plugins = tmp.path().join("plugins");
    let envs = tmp.path().join("environments");
    let workspace = tmp.path().join("workspace");
    let home = tmp.path().join("home");
    for d in [&flows, &reports, &plugins, &envs, &workspace, &home] {
        std::fs::create_dir_all(d).unwrap_or_else(|e| panic!("{e}"));
    }
    // 隔离 GUI 实例元数据，避免测试路由到机器上真实运行的 GUI
    std::env::set_var("MPE_HOME", &home);
    let config_path = tmp.path().join("config.toml");
    let config = format!(
        "[storage]\nflows_dir = {:?}\nreports_dir = {:?}\nplugins_dir = {:?}\nenvironments_dir = {:?}\n",
        flows.to_string_lossy(),
        reports.to_string_lossy(),
        plugins.to_string_lossy(),
        envs.to_string_lossy()
    );
    std::fs::write(&config_path, config).unwrap_or_else(|e| panic!("{e}"));
    std::env::set_var("MPE_CONFIG", &config_path);
    let flow_path = tmp.path().join("test-flow.mpf");
    write_flow_fixture(&flow_path);
    TestEnv {
        _tmp: tmp,
        workspace,
        flow_path,
    }
}

fn sse_content(text: &str) -> String {
    let chunk = json!({
        "choices": [{"delta": {"content": text}, "finish_reason": "stop"}]
    });
    format!("data: {}\n\ndata: [DONE]\n\n", chunk)
}

fn sse_tool_call(id: &str, name: &str, args: &Value) -> String {
    let args_str = args.to_string();
    let chunk = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "function": {"name": name, "arguments": args_str}
                }]
            }
        }]
    });
    format!("data: {}\n\ndata: [DONE]\n\n", chunk)
}

async fn start_mock(responses: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let addr = listener.local_addr().unwrap_or_else(|e| panic!("{e}"));
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let queue_clone = queue.clone();
    let requests_clone = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let queue = queue_clone.clone();
            let requests = requests_clone.clone();
            tokio::spawn(async move {
                let mut buf: Vec<u8> = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_length = 0usize;
                loop {
                    let n = match tokio::time::timeout(
                        Duration::from_secs(5),
                        socket.read(&mut tmp),
                    )
                    .await
                    {
                        Ok(Ok(n)) => n,
                        _ => break,
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos);
                            let headers = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            for line in headers.lines() {
                                if let Some(rest) = line.strip_prefix("content-length:") {
                                    content_length = rest.trim().parse::<usize>().unwrap_or(0);
                                }
                            }
                        }
                    }
                    if let Some(pos) = header_end {
                        if buf.len() >= pos + 4 + content_length {
                            break;
                        }
                    }
                }
                if let Some(pos) = header_end {
                    let body_start = pos + 4;
                    let body_end = (body_start + content_length).min(buf.len());
                    let body = String::from_utf8_lossy(&buf[body_start..body_end]).to_string();
                    requests
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(body);
                }
                let response_body = queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pop_front()
                    .unwrap_or_else(|| sse_content("done"));
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (format!("http://{}/v1", addr), requests)
}

fn base_args(env: &TestEnv, base_url: String) -> AiArgs {
    AiArgs {
        prompt: "创建并运行流程".to_string(),
        workspace: Some(env.workspace.clone()),
        flow: Some(env.flow_path.clone()),
        gui: false,
        base_url: Some(base_url),
        api_key: Some("test-key".to_string()),
        model: Some("mock-model".to_string()),
        max_iterations: Some(10),
        require_verified: false,
        yes: false,
        datasource_config: None,
        env: None,
    }
}

fn registry() -> Arc<NodeRegistry> {
    Arc::new(flow_engine::default_registry::default_registry())
}

#[tokio::test]
async fn headless_batch_pipeline_persists_and_passes_validation() {
    let _guard = lock();
    let env = setup_env();
    let tool_args = json!({
        "nodes": [{
            "id": "s1",
            "type": "script",
            "name": "Script",
            "config": {"script": "fn.variables.set('RESULT','ok');"}
        }],
        "auto_run": true
    });
    let (base_url, requests) = start_mock(vec![
        sse_tool_call("call_1", "batch_create_pipeline", &tool_args),
        sse_content("完成"),
    ])
    .await;
    let args = base_args(&env, base_url);
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let policy = Arc::new(ExecPolicy::default());
    let reg = registry();

    let run = run_headless(&args, reg.clone(), None, cancel_rx, &policy)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(run.json["reason"], "completed");
    assert_eq!(run.json["final_message"], "完成");
    assert_eq!(run.json["verification"]["status"], "passed");

    let reqs = requests.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert_eq!(reqs.len(), 2);
    for req in &reqs {
        let parsed: Value = serde_json::from_str(req).unwrap_or_else(|e| panic!("{e}"));
        let tools = parsed["tools"].as_array().unwrap_or_else(|| panic!("no tools"));
        assert_eq!(tools.len(), 37);
        let messages = parsed["messages"].as_array().unwrap_or_else(|| panic!("no messages"));
        assert_eq!(messages[0]["role"], "system");
        assert!(messages[0]["content"]
            .as_str()
            .unwrap_or_default()
            .contains("MPE Copilot & Flow Architect"));
    }

    let flow = flow_engine::storage::load_flow(&env.flow_path.to_string_lossy())
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(flow.nodes.iter().any(|n| n.name == "Script"));
    let validation = FlowValidator::new().validate_with_registry(&flow, &reg);
    assert!(validation.valid, "errors: {:?}", validation.errors);
}

#[tokio::test]
async fn require_verified_fails_on_invalid_batch_result() {
    let _guard = lock();
    let env = setup_env();
    let tool_args = json!({
        "nodes": [{"type": "unknown:node", "name": "X"}],
        "auto_run": true
    });
    let (base_url, _requests) = start_mock(vec![
        sse_tool_call("call_1", "batch_create_pipeline", &tool_args),
        sse_content("done"),
    ])
    .await;
    let mut args = base_args(&env, base_url);
    args.require_verified = true;
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let policy = Arc::new(ExecPolicy::default());

    let result = execute("json", args, registry(), None, cancel_rx, &policy).await;
    match result {
        Err(CliError::Execution { message, .. }) => {
            assert_eq!(message, "AI run completed but flow verification did not pass");
        }
        other => panic!("expected Execution error, got {:?}", other),
    }
}

#[tokio::test]
async fn missing_provider_config_returns_invalid_args() {
    let _guard = lock();
    let env = setup_env();
    let mut args = base_args(&env, String::new());
    args.base_url = None;
    args.model = None;
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let policy = Arc::new(ExecPolicy::default());
    let result = execute("json", args, registry(), None, cancel_rx, &policy).await;
    match result {
        Err(CliError::InvalidArgs(msg)) => {
            assert!(msg.contains("Missing AI provider config"));
        }
        other => panic!("expected InvalidArgs, got {:?}", other),
    }
}

#[tokio::test]
async fn high_risk_clear_canvas_rejected_without_yes() {
    let _guard = lock();
    let env = setup_env();
    let (base_url, _requests) = start_mock(vec![
        sse_tool_call("call_1", "clear_canvas", &json!({})),
        sse_content("done"),
    ])
    .await;
    let args = base_args(&env, base_url);
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let policy = Arc::new(ExecPolicy::default());
    let run = run_headless(&args, registry(), None, cancel_rx, &policy)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(run.json["reason"], "completed");
    let flow = flow_engine::storage::load_flow(&env.flow_path.to_string_lossy())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(flow.nodes.len(), 1, "clear_canvas must not run without --yes");
}

#[tokio::test]
async fn high_risk_clear_canvas_allowed_with_yes() {
    let _guard = lock();
    let env = setup_env();
    let (base_url, _requests) = start_mock(vec![
        sse_tool_call("call_1", "clear_canvas", &json!({})),
        sse_content("done"),
    ])
    .await;
    let mut args = base_args(&env, base_url);
    args.yes = true;
    let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let policy = Arc::new(ExecPolicy::default());
    let run = run_headless(&args, registry(), None, cancel_rx, &policy)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(run.json["reason"], "completed");
    let flow = flow_engine::storage::load_flow(&env.flow_path.to_string_lossy())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(flow.nodes.len(), 0, "clear_canvas must run with --yes");
}

#[tokio::test]
async fn cancelled_run_returns_error() {
    let _guard = lock();
    let env = setup_env();
    let args = base_args(&env, "http://127.0.0.1:9/v1".to_string());
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(true);
    let policy = Arc::new(ExecPolicy::default());
    let result = execute("json", args, registry(), None, cancel_rx, &policy).await;
    drop(cancel_tx);
    match result {
        Err(CliError::Execution { message, .. }) => assert_eq!(message, "AI run stopped"),
        other => panic!("expected Execution error, got {:?}", other),
    }
}
