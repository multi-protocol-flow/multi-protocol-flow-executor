//! MCP 流程编辑工具（`flow_*`）
//!
//! GUI 运行时把编辑调用转发给 GUI 前端（画布即时反映）；GUI 未运行时走
//! `crate::flow_edit` 的本地文件实现。每个工具显式携带 `flow_uuid` 定位目标流程。

use serde::Deserialize;
use serde_json::{json, Value};

use super::protocol::{CallToolResult, ToolDefinition};

/// 解析入参失败的错误结果
fn invalid_args(tool_name: &str, err: impl std::fmt::Display) -> CallToolResult {
    CallToolResult::error(format!("Invalid arguments for {tool_name}: {err}"))
}

/// 7 个流程编辑工具的 MCP 定义
pub fn edit_tool_definitions() -> Vec<ToolDefinition> {
    fn def(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolDefinition {
        ToolDefinition {
            name: name.to_string(),
            description: description.to_string(),
            input_schema: json!({
                "type": "object",
                "properties": properties,
                "required": required,
            }),
        }
    }

    vec![
        def(
            "flow_node_add",
            "Add a node to a flow file by UUID (GUI updates live when running).",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "type": { "type": "string", "description": "Node type, e.g. 'http:request', 'script'" },
                "name": { "type": "string", "description": "Node name" },
                "config": { "type": "object", "description": "Optional NodeData JSON fields" }
            }),
            &["flow_uuid", "type", "name"],
        ),
        def(
            "flow_node_remove",
            "Remove a node (and its connections) from a flow file by UUID.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "node_uuid": { "type": "string", "description": "Node UUID to remove" }
            }),
            &["flow_uuid", "node_uuid"],
        ),
        def(
            "flow_node_update",
            "Replace a node's config data in a flow file by UUID.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "node_uuid": { "type": "string", "description": "Node UUID to update" },
                "config": { "type": "object", "description": "Optional NodeData JSON fields" }
            }),
            &["flow_uuid", "node_uuid"],
        ),
        def(
            "flow_connection_add",
            "Connect two nodes in a flow file by UUID.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "source_node_uuid": { "type": "string", "description": "Source node UUID" },
                "target_node_uuid": { "type": "string", "description": "Target node UUID" },
                "source_port_id": { "type": "string", "description": "Source port (default 'out')" },
                "target_port_id": { "type": "string", "description": "Target port (default 'in')" }
            }),
            &["flow_uuid", "source_node_uuid", "target_node_uuid"],
        ),
        def(
            "flow_connection_remove",
            "Remove a connection by connection UUID from a flow file.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "connection_id": { "type": "string", "description": "Connection UUID to remove" }
            }),
            &["flow_uuid", "connection_id"],
        ),
        def(
            "flow_variable_set",
            "Set a flow fallback variable (flow.initial_variables) on a flow by UUID.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "key": { "type": "string", "description": "Variable name" },
                "value": { "description": "Variable value (any JSON value)" }
            }),
            &["flow_uuid", "key", "value"],
        ),
        def(
            "flow_variable_remove",
            "Remove a flow fallback variable from a flow by UUID.",
            json!({
                "flow_uuid": { "type": "string", "description": "Target flow UUID" },
                "key": { "type": "string", "description": "Variable name" }
            }),
            &["flow_uuid", "key"],
        ),
    ]
}

/// 是否为内置流程编辑工具
pub fn is_edit_tool(name: &str) -> bool {
    matches!(
        name,
        "flow_node_add"
            | "flow_node_remove"
            | "flow_node_update"
            | "flow_connection_add"
            | "flow_connection_remove"
            | "flow_variable_set"
            | "flow_variable_remove"
    )
}

#[derive(Debug, Clone)]
enum EditOp {
    NodeAdd {
        flow_uuid: String,
        node_type: String,
        name: String,
        config: Option<Value>,
    },
    NodeRemove {
        flow_uuid: String,
        node_uuid: String,
    },
    NodeUpdate {
        flow_uuid: String,
        node_uuid: String,
        config: Option<Value>,
    },
    ConnectionAdd {
        flow_uuid: String,
        source_node_uuid: String,
        target_node_uuid: String,
        source_port_id: String,
        target_port_id: String,
    },
    ConnectionRemove {
        flow_uuid: String,
        connection_id: String,
    },
    VariableSet {
        flow_uuid: String,
        key: String,
        value: Value,
    },
    VariableRemove {
        flow_uuid: String,
        key: String,
    },
}

impl EditOp {
    fn flow_uuid(&self) -> &str {
        match self {
            EditOp::NodeAdd { flow_uuid, .. }
            | EditOp::NodeRemove { flow_uuid, .. }
            | EditOp::NodeUpdate { flow_uuid, .. }
            | EditOp::ConnectionAdd { flow_uuid, .. }
            | EditOp::ConnectionRemove { flow_uuid, .. }
            | EditOp::VariableSet { flow_uuid, .. }
            | EditOp::VariableRemove { flow_uuid, .. } => flow_uuid,
        }
    }

    /// 映射到 GUI copilot 工具名与参数
    fn gui_tool_call(&self) -> (&'static str, Value) {
        match self {
            EditOp::NodeAdd {
                node_type,
                name,
                config,
                ..
            } => {
                let mut args = json!({ "type": node_type, "name": name });
                if let Some(cfg) = config {
                    args["config"] = cfg.clone();
                }
                ("add_node", args)
            }
            EditOp::NodeRemove { node_uuid, .. } => {
                ("delete_nodes", json!({ "node_uuids": [node_uuid] }))
            }
            EditOp::NodeUpdate {
                node_uuid, config, ..
            } => {
                let mut args = json!({ "node_uuid": node_uuid });
                if let Some(cfg) = config {
                    args["config"] = cfg.clone();
                }
                ("update_node_config", args)
            }
            EditOp::ConnectionAdd {
                source_node_uuid,
                target_node_uuid,
                source_port_id,
                target_port_id,
                ..
            } => (
                "connect_nodes",
                json!({
                    "source_node_uuid": source_node_uuid,
                    "target_node_uuid": target_node_uuid,
                    "source_port_id": source_port_id,
                    "target_port_id": target_port_id,
                }),
            ),
            EditOp::ConnectionRemove { connection_id, .. } => (
                "disconnect_nodes",
                json!({ "connection_id": connection_id }),
            ),
            EditOp::VariableSet { key, value, .. } => {
                ("set_flow_variable", json!({ "key": key, "value": value }))
            }
            EditOp::VariableRemove { key, .. } => {
                ("remove_flow_variable", json!({ "key": key }))
            }
        }
    }

    /// 本地文件实现（GUI 未运行时）
    fn apply_local(
        &self,
        flows_dir: &std::path::Path,
    ) -> Result<crate::flow::Flow, crate::flow_edit::FlowEditError> {
        match self {
            EditOp::NodeAdd {
                flow_uuid,
                node_type,
                name,
                config,
            } => {
                let config_json = config.as_ref().map(|v| v.to_string());
                crate::flow_edit::node_add(
                    flows_dir,
                    flow_uuid,
                    node_type,
                    name,
                    config_json.as_deref(),
                )
            }
            EditOp::NodeRemove {
                flow_uuid,
                node_uuid,
            } => crate::flow_edit::node_remove(flows_dir, flow_uuid, node_uuid),
            EditOp::NodeUpdate {
                flow_uuid,
                node_uuid,
                config,
            } => {
                let config_json = config.as_ref().map(|v| v.to_string());
                crate::flow_edit::node_update(flows_dir, flow_uuid, node_uuid, config_json.as_deref())
            }
            EditOp::ConnectionAdd {
                flow_uuid,
                source_node_uuid,
                target_node_uuid,
                source_port_id,
                target_port_id,
            } => crate::flow_edit::connection_add(
                flows_dir,
                flow_uuid,
                source_node_uuid,
                target_node_uuid,
                source_port_id,
                target_port_id,
            ),
            EditOp::ConnectionRemove {
                flow_uuid,
                connection_id,
            } => crate::flow_edit::connection_remove(flows_dir, flow_uuid, connection_id),
            EditOp::VariableSet {
                flow_uuid,
                key,
                value,
            } => {
                let raw = serde_json::to_string(value).unwrap_or_else(|_| value.to_string());
                crate::flow_edit::variable_set(flows_dir, flow_uuid, key, &raw)
            }
            EditOp::VariableRemove { flow_uuid, key } => {
                crate::flow_edit::variable_remove(flows_dir, flow_uuid, key)
            }
        }
    }
}

#[derive(Deserialize)]
struct NodeAddArgs {
    flow_uuid: String,
    #[serde(rename = "type")]
    node_type: String,
    name: String,
    #[serde(default)]
    config: Option<Value>,
}

#[derive(Deserialize)]
struct NodeRemoveArgs {
    flow_uuid: String,
    node_uuid: String,
}

#[derive(Deserialize)]
struct NodeUpdateArgs {
    flow_uuid: String,
    node_uuid: String,
    #[serde(default)]
    config: Option<Value>,
}

#[derive(Deserialize)]
struct ConnectionAddArgs {
    flow_uuid: String,
    source_node_uuid: String,
    target_node_uuid: String,
    #[serde(default)]
    source_port_id: Option<String>,
    #[serde(default)]
    target_port_id: Option<String>,
}

#[derive(Deserialize)]
struct ConnectionRemoveArgs {
    flow_uuid: String,
    connection_id: String,
}

#[derive(Deserialize)]
struct VariableSetArgs {
    flow_uuid: String,
    key: String,
    value: Value,
}

#[derive(Deserialize)]
struct VariableRemoveArgs {
    flow_uuid: String,
    key: String,
}

fn parse_op(tool_name: &str, args: Value) -> Result<EditOp, CallToolResult> {
    match tool_name {
        "flow_node_add" => {
            let a: NodeAddArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::NodeAdd {
                flow_uuid: a.flow_uuid,
                node_type: a.node_type,
                name: a.name,
                config: a.config,
            })
        }
        "flow_node_remove" => {
            let a: NodeRemoveArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::NodeRemove {
                flow_uuid: a.flow_uuid,
                node_uuid: a.node_uuid,
            })
        }
        "flow_node_update" => {
            let a: NodeUpdateArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::NodeUpdate {
                flow_uuid: a.flow_uuid,
                node_uuid: a.node_uuid,
                config: a.config,
            })
        }
        "flow_connection_add" => {
            let a: ConnectionAddArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::ConnectionAdd {
                flow_uuid: a.flow_uuid,
                source_node_uuid: a.source_node_uuid,
                target_node_uuid: a.target_node_uuid,
                source_port_id: a.source_port_id.unwrap_or_else(|| "out".to_string()),
                target_port_id: a.target_port_id.unwrap_or_else(|| "in".to_string()),
            })
        }
        "flow_connection_remove" => {
            let a: ConnectionRemoveArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::ConnectionRemove {
                flow_uuid: a.flow_uuid,
                connection_id: a.connection_id,
            })
        }
        "flow_variable_set" => {
            let a: VariableSetArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::VariableSet {
                flow_uuid: a.flow_uuid,
                key: a.key,
                value: a.value,
            })
        }
        "flow_variable_remove" => {
            let a: VariableRemoveArgs =
                serde_json::from_value(args).map_err(|e| invalid_args(tool_name, e))?;
            Ok(EditOp::VariableRemove {
                flow_uuid: a.flow_uuid,
                key: a.key,
            })
        }
        other => Err(CallToolResult::error(format!(
            "Unknown edit tool: '{other}'"
        ))),
    }
}

/// 执行一个流程编辑工具调用
pub async fn call_edit_tool(tool_name: &str, arguments: Option<Value>) -> CallToolResult {
    let args = arguments.unwrap_or_else(|| json!({}));
    let op = match parse_op(tool_name, args) {
        Ok(op) => op,
        Err(res) => return res,
    };
    let flow_uuid = op.flow_uuid().to_string();
    let flows_dir = crate::storage::get_flows_dir().ok();

    // GUI 运行中：转发给 GUI 前端执行并保存（单写者）
    if let Some(gui) = crate::gui_bridge::find_running_gui().await {
        let (tool, frontend_args) = op.gui_tool_call();
        let request = crate::gui_bridge::ToolCallRequest {
            flow_uuid: Some(flow_uuid.clone()),
            flows_dir: flows_dir.map(|d| d.to_string_lossy().to_string()),
            tool: tool.to_string(),
            arguments: frontend_args,
        };
        match crate::gui_bridge::send_tool_call(&gui, &request).await {
            Ok(outcome) if outcome.ok => {
                return CallToolResult::success(
                    json!({
                        "success": true,
                        "flow_uuid": flow_uuid,
                        "result": outcome.result.unwrap_or(Value::Null),
                    })
                    .to_string(),
                );
            }
            Ok(outcome) => {
                return CallToolResult::error(
                    outcome
                        .error
                        .unwrap_or_else(|| "GUI tool call failed".to_string()),
                );
            }
            Err(e) => return CallToolResult::error(e),
        }
    }

    // GUI 未运行：本地文件实现
    let flows_dir = match flows_dir {
        Some(dir) => dir,
        None => {
            return CallToolResult::error(
                "Failed to resolve flows directory for local flow editing".to_string(),
            )
        }
    };
    match op.apply_local(&flows_dir) {
        Ok(flow) => CallToolResult::success(
            json!({
                "success": true,
                "flow_uuid": flow_uuid,
                "node_count": flow.nodes.len(),
                "connection_count": flow.connections.len(),
            })
            .to_string(),
        ),
        Err(e) => CallToolResult::error(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_cover_all_seven_tools() {
        let defs = edit_tool_definitions();
        let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "flow_node_add",
                "flow_node_remove",
                "flow_node_update",
                "flow_connection_add",
                "flow_connection_remove",
                "flow_variable_set",
                "flow_variable_remove",
            ]
        );
        let add = &defs[0];
        assert_eq!(add.input_schema["type"], "object");
        assert_eq!(add.input_schema["required"], json!(["flow_uuid", "type", "name"]));
        let var = &defs[5];
        assert_eq!(
            var.input_schema["required"],
            json!(["flow_uuid", "key", "value"])
        );
        for d in &defs {
            assert!(is_edit_tool(&d.name));
        }
        assert!(!is_edit_tool("add_node"));
        assert!(!is_edit_tool("flow_node_add_extra"));
    }

    #[test]
    fn parse_op_reports_invalid_arguments() {
        let res = parse_op("flow_node_add", json!({ "flow_uuid": "f" }));
        match res {
            Err(CallToolResult { is_error, content }) => {
                assert!(is_error);
                assert!(content[0].text.contains("Invalid arguments for flow_node_add"));
            }
            Ok(other) => panic!("expected error, got {other:?}"),
        }
    }
}
