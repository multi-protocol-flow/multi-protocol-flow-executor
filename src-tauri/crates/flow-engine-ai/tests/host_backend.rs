//! Headless host tool backend tests.

use flow_engine_ai::tools::host_backend::HostToolContext;
use flow_engine_exec::ExecPolicy;
use flow_engine_executor::default_registry::default_registry;
use flow_engine_executor::storage;
use flow_engine_executor::validator::FlowValidator;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::RwLock;

fn make_ctx(policy: ExecPolicy) -> (tempfile::TempDir, HostToolContext) {
    let tmp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
    let flows = tmp.path().join("flows");
    let envs = tmp.path().join("environments");
    let plugins = tmp.path().join("plugins");
    let ws = tmp.path().join("workspace");
    std::fs::create_dir_all(&flows).unwrap_or_else(|e| panic!("{e}"));
    std::fs::create_dir_all(&envs).unwrap_or_else(|e| panic!("{e}"));
    std::fs::create_dir_all(&plugins).unwrap_or_else(|e| panic!("{e}"));
    std::fs::create_dir_all(&ws).unwrap_or_else(|e| panic!("{e}"));
    let ctx = HostToolContext::new(
        flows,
        envs,
        plugins,
        Some(ws),
        Arc::new(RwLock::new(Arc::new(default_registry()))),
        Arc::new(RwLock::new(None)),
        Arc::new(policy),
        "http://127.0.0.1:9/marketplace".to_string(),
        HashMap::new(),
    );
    (tmp, ctx)
}

fn ctx() -> (tempfile::TempDir, HostToolContext) {
    make_ctx(ExecPolicy::default())
}

fn flow_file_path(ctx: &HostToolContext, uuid: &str) -> std::path::PathBuf {
    let (_, path) = storage::load_flow_file_with_path(uuid, &ctx.flows_dir)
        .unwrap_or_else(|e| panic!("{e}"));
    path
}

#[tokio::test]
async fn create_flow_add_node_persists_to_disk() {
    let (_tmp, ctx) = ctx();
    let created = ctx
        .execute_tool("create_flow", json!({"name": "Demo"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let uuid = created["uuid"].as_str().unwrap_or_default().to_string();
    assert!(created["success"].as_bool().unwrap_or(false));
    assert!(created["file_path"].as_str().is_some());

    let added = ctx
        .execute_tool(
            "add_node",
            json!({
                "type": "http:request",
                "name": "Login",
                "config": {"method": "POST", "url": "https://api.example.com/login"}
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(added["type"], "http:request");
    assert!(added["success"].as_bool().unwrap_or(false));

    let path = flow_file_path(&ctx, &uuid);
    let persisted = storage::load_flow(&path.to_string_lossy()).unwrap_or_else(|e| panic!("{e}"));
    assert!(persisted.nodes.iter().any(|n| n.name == "Login"));
    let login = persisted
        .nodes
        .iter()
        .find(|n| n.name == "Login")
        .unwrap_or_else(|| panic!("node missing"));
    let data = serde_json::to_value(&login.data).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(data["method"], "post");
    assert_eq!(data["url"], "https://api.example.com/login");
}

#[tokio::test]
async fn batch_create_pipeline_valid_and_invalid() {
    let (_tmp, ctx) = ctx();
    ctx.execute_tool("create_flow", json!({"name": "Pipe"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));

    let valid = ctx
        .execute_tool(
            "batch_create_pipeline",
            json!({
                "nodes": [
                    {
                        "id": "login",
                        "type": "http:request",
                        "name": "Login",
                        "config": {"method": "post", "url": "https://api.example.com/login", "body_type": "body", "body": "{}"}
                    }
                ],
                "auto_run": false
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(valid["success"], true);
    assert_eq!(valid["validation"]["valid"], true, "validation: {}", valid["validation"]);
    assert_eq!(valid["verification"]["status"], "not_run", "validation: {}", valid["validation"]);

    let flow = ctx.active_flow.read().await.clone().unwrap_or_else(|| panic!("no flow"));
    let registry = default_registry();
    let validation = FlowValidator::new().validate_with_registry(&flow, &registry);
    assert!(validation.valid, "errors: {:?}", validation.errors);

    let invalid = ctx
        .execute_tool(
            "batch_create_pipeline",
            json!({
                "nodes": [{"type": "unknown:node", "name": "X"}],
                "auto_run": true
            }),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(invalid["verification"]["status"], "invalid");
    assert_eq!(invalid["verification"]["executed"], false);
    assert_eq!(invalid["validation"]["valid"], false);
    assert!(ctx.last_report.read().await.is_none());
}

#[tokio::test]
async fn run_flow_invalid_returns_before_executor() {
    let (_tmp, ctx) = ctx();
    ctx.execute_tool("create_flow", json!({"name": "Empty"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    ctx.execute_tool("clear_canvas", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let res = ctx
        .execute_tool("run_flow", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(res["success"], false);
    assert_eq!(res["status"], "invalid");
    assert_eq!(res["execution_time_ms"], 0);
    assert!(res["diagnostic_summary"]
        .as_str()
        .unwrap_or_default()
        .contains("Flow validation failed"));
    assert!(ctx.last_report.read().await.is_none());
}

#[tokio::test]
async fn environment_tools_read_and_write_base_layer() {
    let (_tmp, ctx) = ctx();
    ctx.execute_tool(
        "set_environment_variable",
        json!({"env_name": "dev", "key": "BASE_URL", "value": "http://localhost:8080"}),
    )
    .await
    .unwrap_or_else(|e| panic!("{e}"));
    let switched = ctx
        .execute_tool("switch_active_environment", json!({"env_name": "dev"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(switched["active_environment"], "dev");
    let listed = ctx
        .execute_tool("list_environments", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(listed["active_environment"], "dev");
    let empty = Vec::new();
    let envs = listed["environments"].as_array().unwrap_or(&empty);
    assert_eq!(envs.len(), 1);
    assert_eq!(envs[0]["name"], "dev");
    assert_eq!(envs[0]["variable_count"], 1);
    assert_eq!(envs[0]["variables"]["BASE_URL"], "http://localhost:8080");
}

#[tokio::test]
async fn flow_list_open_and_save_tools() {
    let (_tmp, ctx) = ctx();
    let first = ctx
        .execute_tool("create_flow", json!({"name": "FirstFlow"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let first_uuid = first["uuid"].as_str().unwrap_or_default().to_string();
    let second = ctx
        .execute_tool("create_flow", json!({"name": "SecondFlow"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let second_uuid = second["uuid"].as_str().unwrap_or_default().to_string();
    let listed = ctx
        .execute_tool("list_flows", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(listed["count"], 2);
    assert!(listed["flows"][0]["filePath"].as_str().is_some());
    let opened = ctx
        .execute_tool("open_flow", json!({"name": "FirstFlow"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(opened["uuid"], first_uuid.as_str());
    let active = ctx.active_flow.read().await.clone().unwrap_or_else(|| panic!("no active"));
    assert_eq!(active.uuid, first_uuid);
    let opened_by_uuid = ctx
        .execute_tool("open_flow", json!({"uuid": second_uuid}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(opened_by_uuid["uuid"], second_uuid.as_str());
    let active = ctx.active_flow.read().await.clone().unwrap_or_else(|| panic!("no active"));
    assert_eq!(active.uuid, second_uuid);
    let saved = ctx
        .execute_tool("save_current_flow", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(saved["success"], true);
    assert_eq!(saved["uuid"], second_uuid.as_str());
}

#[tokio::test]
async fn node_type_schema_and_flow_nodes_config() {
    let (_tmp, ctx) = ctx();
    let schema = ctx
        .execute_tool("get_node_type_schema", json!({"node_type": "http:request"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(schema["success"], true);
    assert!(schema["default_config"].is_object());
    let unknown = ctx
        .execute_tool("get_node_type_schema", json!({"node_type": "custom:thing"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(unknown["builtin_schema"].is_null());
    assert!(unknown["hint"].as_str().unwrap_or_default().contains("plugin or custom"));

    ctx.execute_tool("create_flow", json!({"name": "Cfg"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let cfg = ctx
        .execute_tool("get_flow_nodes_config", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(cfg["total_flow_nodes"], 1);
    assert_eq!(cfg["nodes"][0]["type"], "entry");
}

#[tokio::test]
async fn workspace_tools_read_search_and_scan() {
    let (_tmp, ctx) = ctx();
    let ws = ctx.workspace_dir.clone().unwrap_or_else(|| panic!("no ws"));
    std::fs::write(ws.join("main.rs"), "fn main() {\n    println!(\"hello\");\n}\n")
        .unwrap_or_else(|e| panic!("{e}"));
    std::fs::write(ws.join("Cargo.toml"), "[package]\nname=\"demo\"\n")
        .unwrap_or_else(|e| panic!("{e}"));
    let read = ctx
        .execute_tool(
            "read_source_code",
            json!({"file_path": "main.rs", "start_line": 1, "max_lines": 10}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(read["content"].as_str().unwrap_or_default().contains("println!"));
    assert!(read["full_path"].as_str().unwrap_or_default().ends_with("main.rs"));
    let search = ctx
        .execute_tool(
            "search_project_code",
            json!({"pattern": "println", "ext": "rs"}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(search["matches_count"].as_u64().unwrap_or(0) >= 1);
    let scan = ctx
        .execute_tool("scan_project_structure", json!({}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(scan["tech_stack"].as_str().unwrap_or_default().contains("Rust"));
}

#[tokio::test]
async fn terminal_tool_is_gated_by_exec_policy() {
    let (_tmp, disabled) = ctx();
    let err = disabled
        .execute_tool("run_terminal_command", json!({"command": "echo hi"}))
        .await
        .err()
        .unwrap_or_else(|| panic!("expected gate error"));
    assert!(err.contains("--allow-exec and --allow-shell"));

    let (_tmp2, allowed) = make_ctx(ExecPolicy::cli(true, vec![], true));
    let res = allowed
        .execute_tool(
            "run_terminal_command",
            json!({"command": "printf hello", "timeout_secs": 5}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(res["stdout"], "hello");
    assert_eq!(res["exit_code"], 0);
    assert_eq!(res["timed_out"], false);

    let (_tmp3, restricted) = make_ctx(ExecPolicy::cli(true, vec!["ls".to_string()], true));
    let err = restricted
        .execute_tool("run_terminal_command", json!({"command": "rm -rf /tmp/x"}))
        .await
        .err()
        .unwrap_or_else(|| panic!("expected whitelist error"));
    assert!(err.contains("Program not allowed by --allow-exec-cmd"));
}

#[tokio::test]
async fn unknown_tool_returns_error_and_update_node_config_normalizes() {
    let (_tmp, ctx) = ctx();
    let err = ctx
        .execute_tool("nope", json!({}))
        .await
        .err()
        .unwrap_or_else(|| panic!("expected unknown tool error"));
    assert_eq!(err, "Unknown AI tool: \"nope\"");

    ctx.execute_tool("create_flow", json!({"name": "Upd"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let added = ctx
        .execute_tool(
            "add_node",
            json!({"type": "script", "name": "S", "config": {"script": "fn.console.log(1)"}}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let uuid = added["node_uuid"].as_str().unwrap_or_default();
    let updated = ctx
        .execute_tool(
            "update_node_config",
            json!({"node_uuid": uuid, "name": "S2", "config": {"script": "fn.console.log(2)"}}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(updated["success"], true);
    let detail = ctx
        .execute_tool("get_node_detail", json!({"node_uuid": uuid}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(detail["node"]["name"], "S2");
    assert_eq!(detail["node"]["config"]["script"], "fn.console.log(2)");
    let _ = Path::new("unused");
    let _: Value = json!(null);
}
#[tokio::test]
async fn workspace_tools_confine_paths_to_workspace() {
    let (_tmp, ctx) = ctx();
    let ws = ctx.workspace_dir.clone().unwrap_or_else(|| panic!("no ws"));
    let outside = ws.parent().unwrap_or_else(|| panic!("no parent")).join("secret.txt");
    std::fs::write(&outside, "top-secret").unwrap_or_else(|e| panic!("{e}"));
    let err = ctx
        .execute_tool(
            "read_source_code",
            json!({"file_path": outside.to_string_lossy()}),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("expected workspace confinement error"));
    assert!(err.contains("outside the active workspace"));
    let err = ctx
        .execute_tool(
            "scan_project_structure",
            json!({"workspace_dir": ws.parent().unwrap_or(&ws).to_string_lossy()}),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("expected workspace confinement error"));
    assert!(err.contains("outside the active workspace"));
}

#[tokio::test]
async fn terminal_allowed_programs_rejects_shell_metacharacters() {
    let (_tmp, restricted) = make_ctx(ExecPolicy::cli(true, vec!["ls".to_string()], true));
    for command in ["ls && echo pwn", "ls; echo pwn", "ls | cat", "ls $(id)"] {
        let err = restricted
            .execute_tool("run_terminal_command", json!({"command": command}))
            .await
            .err()
            .unwrap_or_else(|| panic!("expected metachar error for {command}"));
        assert!(err.contains("shell metacharacters"), "err={err}");
    }
}

#[tokio::test]
async fn invalid_builtin_node_config_is_rejected_and_null_config_uses_defaults() {
    let (_tmp, ctx) = ctx();
    ctx.execute_tool("create_flow", json!({"name": "Strict"}))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let err = ctx
        .execute_tool(
            "add_node",
            json!({
                "type": "http:request",
                "name": "BadHeaders",
                "config": {"headers": {"X-Test": 1}}
            }),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("expected invalid config error"));
    assert!(err.contains("Invalid configuration for node type http:request"));
    let ok = ctx
        .execute_tool(
            "add_node",
            json!({"type": "http:request", "name": "NullCfg", "config": null}),
        )
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(ok["success"], true);
    let registry = default_registry();
    let data = flow_engine_ai::tools::host_backend::build_node_data(
        "http:request",
        &Value::Null,
        &registry,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    match data {
        flow_engine_core::node_config::NodeData::Http(cfg) => {
            assert_eq!(cfg.method, flow_engine_core::node_config::HttpMethod::Get);
            assert_eq!(cfg.timeout_ms, Some(30000));
        }
        other => panic!("expected Http, got {:?}", other),
    }
}
