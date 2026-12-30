//! 流程文件编辑操作（CLI / MCP 共享的文件级实现）
//!
//! 所有函数按 UUID 从 `flows_dir` 加载流程文件、应用变更、写回磁盘并返回最终 `Flow`。
//! GUI 未运行时 CLI `flow edit` 与 MCP 编辑工具走本模块；GUI 运行时由 GUI 前端执行。

use std::collections::HashMap;
use std::path::Path;

use crate::connection::Connection;
use crate::flow::Flow;
use crate::node::{Node, NodePosition};
use crate::node_config::NodeData;
use crate::node_types;
use crate::storage;

/// 流程编辑错误（区分参数/数据错误与 I/O、执行错误）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowEditError {
    /// 参数或数据错误（未知节点类型、节点不存在、配置解析失败等）
    InvalidArgs(String),
    /// 加载/保存失败等执行错误
    Execution(String),
}

impl std::fmt::Display for FlowEditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlowEditError::InvalidArgs(msg) | FlowEditError::Execution(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for FlowEditError {}

fn load_flow(flows_dir: &Path, flow_uuid: &str) -> Result<Flow, FlowEditError> {
    storage::load_flow_file(flow_uuid, flows_dir).map_err(FlowEditError::Execution)
}

fn save_flow(flows_dir: &Path, flow: &Flow) -> Result<(), FlowEditError> {
    storage::save_flow_file(flow, flows_dir).map_err(FlowEditError::Execution)
}

/// 解析字符串为节点类型（已知内置类型或含 `:` 的插件类型）
fn parse_node_type(type_str: &str) -> Result<String, FlowEditError> {
    let is_known = matches!(
        type_str,
        node_types::ENTRY
            | node_types::HTTP
            | node_types::CONDITIONAL
            | node_types::END
            | node_types::WS_CONNECT
            | node_types::WS_SEND_COLLECT
            | node_types::WS_CLOSE
            | node_types::ASSERTION
            | node_types::SCRIPT
            | node_types::TCP_CONNECT
            | node_types::TCP_SEND
            | node_types::TCP_RECEIVE
            | node_types::TCP_CLOSE
            | node_types::UDP_BIND
            | node_types::UDP_SEND_TO
            | node_types::UDP_RECV_FROM
            | node_types::UDP_CLOSE
            | node_types::SSE_CONNECT
            | node_types::SSE_LISTEN
            | node_types::SSE_DISCONNECT
            | node_types::GRAPHQL_CONNECT
            | node_types::GRAPHQL_QUERY
            | node_types::GRAPHQL_SUBSCRIBE
            | node_types::GRAPHQL_INTROSPECT
            | node_types::GRAPHQL_DISCONNECT
            | "proxy"
            | "variable:extractor"
    ) || type_str.contains(':');

    if is_known {
        Ok(type_str.to_string())
    } else {
        Err(FlowEditError::InvalidArgs(format!(
            "invalid node type '{}'",
            type_str
        )))
    }
}

/// 由节点类型与可选配置 JSON 构造 `NodeData`
fn create_node_data(node_type: &str, config_json: Option<&str>) -> Result<NodeData, FlowEditError> {
    if let Some(json_str) = config_json {
        let data: NodeData = serde_json::from_str(json_str)
            .map_err(|e| FlowEditError::InvalidArgs(format!("failed to parse node config: {}", e)))?;
        return Ok(data);
    }

    Ok(default_node_data(node_type))
}

/// 返回节点类型的默认 `NodeData`
fn default_node_data(node_type: &str) -> NodeData {
    match node_type {
        node_types::ENTRY => NodeData::entry(),
        node_types::HTTP => NodeData::http(""),
        node_types::CONDITIONAL => NodeData::conditional_simple(
            "",
            crate::node_config::ConditionOperator::Equal,
            serde_json::Value::Null,
        ),
        node_types::END => NodeData::End(Default::default()),
        node_types::WS_CONNECT => NodeData::ws_connect(""),
        node_types::WS_SEND_COLLECT => NodeData::ws_send_collect("", ""),
        node_types::WS_CLOSE => NodeData::ws_close(""),
        node_types::ASSERTION => NodeData::assertion(),
        node_types::SCRIPT => NodeData::script(""),
        node_types::TCP_CONNECT => NodeData::TcpConnect(Default::default()),
        node_types::TCP_SEND => NodeData::TcpSend(Default::default()),
        node_types::TCP_RECEIVE => NodeData::TcpReceive(Default::default()),
        node_types::TCP_CLOSE => NodeData::TcpClose(Default::default()),
        node_types::UDP_BIND => NodeData::UdpBind(Default::default()),
        node_types::UDP_SEND_TO => NodeData::UdpSendTo(Default::default()),
        node_types::UDP_RECV_FROM => NodeData::UdpRecvFrom(Default::default()),
        node_types::UDP_CLOSE => NodeData::UdpClose(Default::default()),
        node_types::SSE_CONNECT => NodeData::SseConnect(Default::default()),
        node_types::SSE_LISTEN => NodeData::SseListen(Default::default()),
        node_types::SSE_DISCONNECT => NodeData::SseDisconnect(Default::default()),
        node_types::GRAPHQL_CONNECT => NodeData::GraphqlConnect(Default::default()),
        node_types::GRAPHQL_QUERY => NodeData::GraphqlQuery(Default::default()),
        node_types::GRAPHQL_SUBSCRIBE => NodeData::GraphqlSubscribe(Default::default()),
        node_types::GRAPHQL_INTROSPECT => NodeData::GraphqlIntrospect(Default::default()),
        node_types::GRAPHQL_DISCONNECT => NodeData::GraphqlDisconnect(Default::default()),
        "proxy" => NodeData::Proxy(Default::default()),
        "variable:extractor" => NodeData::VariableExtractor(Default::default()),
        _ if node_type.contains(':') => NodeData::Plugin(serde_json::json!({ "type": node_type })),
        _ => NodeData::entry(),
    }
}

/// 新节点自动位置（最右节点 x + 250）
fn auto_position(nodes: &[Node]) -> NodePosition {
    let max_x = nodes.iter().map(|n| n.position.x).fold(0.0_f64, f64::max);
    NodePosition {
        x: max_x + 250.0,
        y: 0.0,
    }
}

/// 添加节点并保存
pub fn node_add(
    flows_dir: &Path,
    flow_uuid: &str,
    node_type: &str,
    name: &str,
    config_json: Option<&str>,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let node_type = parse_node_type(node_type)?;
    let data = create_node_data(&node_type, config_json)?;

    let node = Node {
        uuid: uuid::Uuid::new_v4().to_string(),
        node_type,
        name: name.to_string(),
        position: auto_position(&flow.nodes),
        data,
        ports: None,
        has_breakpoint: None,
        on_error: None,
    };
    flow.nodes.push(node);
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 移除节点及其关联连接并保存
pub fn node_remove(
    flows_dir: &Path,
    flow_uuid: &str,
    node_uuid: &str,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let node_idx = flow
        .nodes
        .iter()
        .position(|n| n.uuid == node_uuid)
        .ok_or_else(|| FlowEditError::InvalidArgs(format!("node not found: {}", node_uuid)))?;

    flow.nodes.remove(node_idx);
    flow.connections
        .retain(|c| c.source_node_uuid != node_uuid && c.target_node_uuid != node_uuid);
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 更新节点配置（可选改名等由 `config_json` 的 `NodeData` 全量替换）并保存
pub fn node_update(
    flows_dir: &Path,
    flow_uuid: &str,
    node_uuid: &str,
    config_json: Option<&str>,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let node = flow
        .nodes
        .iter_mut()
        .find(|n| n.uuid == node_uuid)
        .ok_or_else(|| FlowEditError::InvalidArgs(format!("node not found: {}", node_uuid)))?;

    if let Some(json_str) = config_json {
        let new_data: NodeData = serde_json::from_str(json_str)
            .map_err(|e| FlowEditError::InvalidArgs(format!("failed to parse node config: {}", e)))?;
        node.data = new_data;
    }
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 添加连接并保存
pub fn connection_add(
    flows_dir: &Path,
    flow_uuid: &str,
    source: &str,
    target: &str,
    source_port: &str,
    target_port: &str,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;

    if !flow.nodes.iter().any(|n| n.uuid == source) {
        return Err(FlowEditError::InvalidArgs(format!(
            "source node not found: {}",
            source
        )));
    }
    if !flow.nodes.iter().any(|n| n.uuid == target) {
        return Err(FlowEditError::InvalidArgs(format!(
            "target node not found: {}",
            target
        )));
    }

    let connection = Connection {
        id: uuid::Uuid::new_v4().to_string(),
        source_node_uuid: source.to_string(),
        target_node_uuid: target.to_string(),
        source_port_id: source_port.to_string(),
        target_port_id: target_port.to_string(),
    };
    flow.connections.push(connection);
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 移除连接并保存
pub fn connection_remove(
    flows_dir: &Path,
    flow_uuid: &str,
    connection_id: &str,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let before = flow.connections.len();
    flow.connections.retain(|c| c.id != connection_id);
    if flow.connections.len() == before {
        return Err(FlowEditError::InvalidArgs(format!(
            "connection not found: {}",
            connection_id
        )));
    }
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 设置流程兜底变量（`flow.initial_variables`）并保存
pub fn variable_set(
    flows_dir: &Path,
    flow_uuid: &str,
    key: &str,
    value: &str,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let json_value: serde_json::Value =
        serde_json::from_str(value).unwrap_or_else(|_| serde_json::Value::String(value.to_string()));

    let vars = flow.initial_variables.get_or_insert_with(HashMap::new);
    vars.insert(key.to_string(), json_value);
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

/// 移除流程兜底变量并保存（清空后置回 `None`）
pub fn variable_remove(
    flows_dir: &Path,
    flow_uuid: &str,
    key: &str,
) -> Result<Flow, FlowEditError> {
    let mut flow = load_flow(flows_dir, flow_uuid)?;
    let removed = flow
        .initial_variables
        .as_mut()
        .and_then(|vars| vars.remove(key));
    if removed.is_none() {
        return Err(FlowEditError::InvalidArgs(format!(
            "variable not found: {}",
            key
        )));
    }
    if flow
        .initial_variables
        .as_ref()
        .is_some_and(|vars| vars.is_empty())
    {
        flow.initial_variables = None;
    }
    save_flow(flows_dir, &flow)?;
    Ok(flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::Flow;

    fn seed_flow(dir: &Path, flow_uuid: &str) -> Flow {
        let entry = Node {
            uuid: "entry-1".to_string(),
            node_type: node_types::ENTRY.to_string(),
            name: "Entry".to_string(),
            position: NodePosition { x: 0.0, y: 0.0 },
            data: NodeData::entry(),
            ports: None,
            has_breakpoint: None,
            on_error: None,
        };
        let flow = Flow {
            uuid: flow_uuid.to_string(),
            name: "Edit Test".to_string(),
            nodes: vec![entry],
            ..Default::default()
        };
        save_flow(dir, &flow).expect("seed save");
        flow
    }

    #[test]
    fn node_add_update_remove_round_trip() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let fid = "flow-edit-test-node";
        seed_flow(dir, fid);

        let added = node_add(dir, fid, "script", "Script 1", None).expect("add");
        assert_eq!(added.nodes.len(), 2);
        let script_uuid = added
            .nodes
            .iter()
            .find(|n| n.name == "Script 1")
            .expect("added node")
            .uuid
            .clone();

        // 持久化成功：重新加载可见新节点
        let reloaded = load_flow(dir, fid).expect("reload");
        assert_eq!(reloaded.nodes.len(), 2);

        let config = serde_json::json!({
            "type": "script",
            "script": "console.log('updated');"
        })
        .to_string();
        let updated = node_update(dir, fid, &script_uuid, Some(&config)).expect("update");
        let node = updated
            .nodes
            .iter()
            .find(|n| n.uuid == script_uuid)
            .expect("updated node");
        match &node.data {
            NodeData::Script(cfg) => assert!(cfg.script.contains("updated")),
            other => panic!("unexpected data: {other:?}"),
        }

        let removed = node_remove(dir, fid, &script_uuid).expect("remove");
        assert_eq!(removed.nodes.len(), 1);

        let err = node_remove(dir, fid, &script_uuid).expect_err("missing node");
        assert!(matches!(
            err,
            FlowEditError::InvalidArgs(ref m) if m.contains("node not found")
        ));
    }

    #[test]
    fn invalid_node_type_is_invalid_args() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let fid = "flow-edit-test-invalid";
        seed_flow(dir, fid);
        let err = node_add(dir, fid, "not-a-type", "X", None).expect_err("invalid type");
        assert!(matches!(err, FlowEditError::InvalidArgs(_)));
    }

    #[test]
    fn connection_add_and_remove_round_trip() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let fid = "flow-edit-test-conn";
        seed_flow(dir, fid);
        let with_node = node_add(dir, fid, "script", "S", None).expect("add");
        let script_uuid = with_node
            .nodes
            .iter()
            .find(|n| n.name == "S")
            .expect("node")
            .uuid
            .clone();

        let with_conn =
            connection_add(dir, fid, "entry-1", &script_uuid, "out", "in").expect("connection add");
        assert_eq!(with_conn.connections.len(), 1);
        let conn_id = with_conn.connections[0].id.clone();

        let without = connection_remove(dir, fid, &conn_id).expect("remove");
        assert!(without.connections.is_empty());

        let err = connection_remove(dir, fid, &conn_id).expect_err("missing");
        assert!(matches!(
            err,
            FlowEditError::InvalidArgs(ref m) if m.contains("connection not found")
        ));

        let err = connection_add(dir, fid, "no-such-node", &script_uuid, "out", "in")
            .expect_err("missing source");
        assert!(matches!(
            err,
            FlowEditError::InvalidArgs(ref m) if m.contains("source node not found")
        ));
    }

    #[test]
    fn variable_set_and_remove_round_trip() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        let fid = "flow-edit-test-vars";
        seed_flow(dir, fid);

        let set = variable_set(dir, fid, "token", "\"abc\"").expect("set");
        assert_eq!(
            set.initial_variables
                .as_ref()
                .and_then(|vars| vars.get("token")),
            Some(&serde_json::json!("abc"))
        );

        let removed = variable_remove(dir, fid, "token").expect("remove");
        assert!(removed.initial_variables.is_none());

        let err = variable_remove(dir, fid, "token").expect_err("missing");
        assert!(matches!(
            err,
            FlowEditError::InvalidArgs(ref m) if m.contains("variable not found")
        ));
    }
}
