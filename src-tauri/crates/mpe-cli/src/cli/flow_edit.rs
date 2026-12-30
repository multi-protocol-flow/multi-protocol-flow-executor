//! mpe flow edit subcommand — node/connection/variable CRUD operations
//!
//! GUI 运行时通过 loopback `/tool-call` 把编辑交给 GUI 前端执行（单写者，画布即时反映）；
//! GUI 未运行时走 `flow_engine::flow_edit` 的本地文件实现。两种路径输出格式一致。

use super::config::AppConfig;
use super::output::CliOutput;
use super::CliError;
use super::FlowEditCommands;

use flow_engine::flow::Flow;
use flow_engine::flow_edit::FlowEditError;
use flow_engine::gui_bridge::{send_tool_call, ToolCallRequest};
use flow_engine::storage::FlowFile;
use std::path::Path;

/// 将 `FlowEditError` 映射为 `CliError`（保持参数错误与执行错误的分类）
fn to_cli_error(e: FlowEditError) -> CliError {
    match e {
        FlowEditError::InvalidArgs(msg) => CliError::InvalidArgs(msg),
        FlowEditError::Execution(msg) => CliError::execution(msg),
    }
}

/// 输出与本地路径一致的 `FlowFile` JSON
fn print_flow(flow: Flow) {
    let flow_file = FlowFile {
        _version: 1,
        flow,
        _meta: None,
    };
    let output = CliOutput::success(&flow_file);
    super::output::output_json(&output);
}

/// 解析配置 JSON 字符串为 `serde_json::Value`
fn parse_config(config: &Option<String>) -> Result<Option<serde_json::Value>, CliError> {
    match config {
        Some(raw) => serde_json::from_str::<serde_json::Value>(raw)
            .map(Some)
            .map_err(|e| CliError::InvalidArgs(format!("failed to parse node config: {}", e))),
        None => Ok(None),
    }
}

/// 将 CLI 子命令映射为 GUI copilot 工具名与参数
fn build_remote_call(
    command: &FlowEditCommands,
) -> Result<(String, String, serde_json::Value), CliError> {
    match command {
        FlowEditCommands::NodeAdd {
            flow,
            r#type,
            name,
            config,
        } => {
            let mut args = serde_json::json!({ "type": r#type, "name": name });
            if let Some(cfg) = parse_config(config)? {
                args["config"] = cfg;
            }
            Ok((flow.clone(), "add_node".to_string(), args))
        }
        FlowEditCommands::NodeRemove { flow, node } => Ok((
            flow.clone(),
            "delete_nodes".to_string(),
            serde_json::json!({ "node_uuids": [node] }),
        )),
        FlowEditCommands::NodeUpdate {
            flow,
            node,
            config,
        } => {
            let mut args = serde_json::json!({ "node_uuid": node });
            if let Some(cfg) = parse_config(config)? {
                args["config"] = cfg;
            }
            Ok((flow.clone(), "update_node_config".to_string(), args))
        }
        FlowEditCommands::ConnectionAdd {
            flow,
            source,
            target,
            source_port,
            target_port,
        } => Ok((
            flow.clone(),
            "connect_nodes".to_string(),
            serde_json::json!({
                "source_node_uuid": source,
                "target_node_uuid": target,
                "source_port_id": source_port,
                "target_port_id": target_port,
            }),
        )),
        FlowEditCommands::ConnectionRemove { flow, connection } => Ok((
            flow.clone(),
            "disconnect_nodes".to_string(),
            serde_json::json!({ "connection_id": connection }),
        )),
        FlowEditCommands::VariableSet { flow, key, value } => {
            let parsed: serde_json::Value = serde_json::from_str(value)
                .unwrap_or_else(|_| serde_json::Value::String(value.clone()));
            Ok((
                flow.clone(),
                "set_flow_variable".to_string(),
                serde_json::json!({ "key": key, "value": parsed }),
            ))
        }
        FlowEditCommands::VariableRemove { flow, key } => Ok((
            flow.clone(),
            "remove_flow_variable".to_string(),
            serde_json::json!({ "key": key }),
        )),
    }
}

/// 调用共享的本地文件编辑实现
fn run_local(flows_dir: &Path, command: &FlowEditCommands) -> Result<Flow, FlowEditError> {
    match command {
        FlowEditCommands::NodeAdd {
            flow,
            r#type,
            name,
            config,
        } => flow_engine::flow_edit::node_add(
            flows_dir,
            flow,
            r#type,
            name,
            config.as_deref(),
        ),
        FlowEditCommands::NodeRemove { flow, node } => {
            flow_engine::flow_edit::node_remove(flows_dir, flow, node)
        }
        FlowEditCommands::NodeUpdate {
            flow,
            node,
            config,
        } => flow_engine::flow_edit::node_update(flows_dir, flow, node, config.as_deref()),
        FlowEditCommands::ConnectionAdd {
            flow,
            source,
            target,
            source_port,
            target_port,
        } => flow_engine::flow_edit::connection_add(
            flows_dir,
            flow,
            source,
            target,
            source_port,
            target_port,
        ),
        FlowEditCommands::ConnectionRemove { flow, connection } => {
            flow_engine::flow_edit::connection_remove(flows_dir, flow, connection)
        }
        FlowEditCommands::VariableSet { flow, key, value } => {
            flow_engine::flow_edit::variable_set(flows_dir, flow, key, value)
        }
        FlowEditCommands::VariableRemove { flow, key } => {
            flow_engine::flow_edit::variable_remove(flows_dir, flow, key)
        }
    }
}

/// Execute flow edit subcommand
pub async fn execute(_format: &str, command: FlowEditCommands) -> Result<(), CliError> {
    let config = AppConfig::load().map_err(CliError::Config)?;
    let flows_dir = &config.flows_dir;

    // GUI 运行中：编辑路由给 GUI 前端执行并保存（单写者，画布即时反映）
    if let Some(gui) = flow_engine::gui_bridge::find_running_gui().await {
        let (flow_uuid, tool, arguments) = build_remote_call(&command)?;
        let request = ToolCallRequest {
            flow_uuid: Some(flow_uuid.clone()),
            flows_dir: Some(flows_dir.to_string_lossy().to_string()),
            tool: tool.clone(),
            arguments,
        };
        let outcome = send_tool_call(&gui, &request)
            .await
            .map_err(CliError::execution)?;
        if !outcome.ok {
            return Err(CliError::execution(outcome.error.unwrap_or_else(|| {
                format!("GUI failed to execute tool '{}'", tool)
            })));
        }
        let flow = flow_engine::storage::load_flow_file(&flow_uuid, flows_dir)
            .map_err(CliError::execution)?;
        print_flow(flow);
        return Ok(());
    }

    // GUI 未运行：本地文件编辑
    let flow = run_local(flows_dir, &command).map_err(to_cli_error)?;
    print_flow(flow);
    Ok(())
}
