/**
 * 外部运行（CLI / MCP）事件与 Tool-call 桥类型
 *
 * 与 Rust 侧 `flow-engine/src/gui_bridge.rs` 的 `ExternalRunEvent`、
 * `ToolCallRequest/Outcome` 及 `mcp_server/telemetry.rs` 的 `McpTelemetryEvent` 对齐。
 */

export type ExternalRunSource = 'cli' | 'mcp';
export type ExternalRunStatus = 'running' | 'success' | 'failed' | 'cancelled';
export type ExternalNodeStatus = 'running' | 'success' | 'failed' | 'cancelled';

/** 与 flow-engine mcp_server/telemetry.rs McpTelemetryEvent 对齐（snake_case） */
export interface McpTelemetryPayload {
  event: string;
  tool_name: string;
  execution_id: string;
  duration_ms: number;
  success: boolean;
  error?: string;
  timestamp: number;
  flow_uuid?: string;
  flow_path?: string;
}

/** 外部运行状态（横幅展示 + 画布节点高亮数据源） */
export interface ExternalRunState {
  runId: string;
  source: ExternalRunSource;
  flowUuid: string | null;
  flowName: string | null;
  flowFile: string | null;
  toolName: string | null;
  status: ExternalRunStatus;
  totalNodes: number;
  completedNodes: number;
  nodeStatuses: Record<string, ExternalNodeStatus>;
  error: string | null;
  startedAt: number;
  finishedAt: number | null;
  durationMs: number | null;
}

/** `mpe://external-run-event` 载荷（与 Rust `ExternalRunEvent` 的 kind/字段一一对应） */
export type ExternalRunEventPayload =
  | {
      kind: 'flowStarted';
      runId: string;
      source: ExternalRunSource;
      flowFile: string | null;
      flowUuid: string;
      flowName: string;
      totalNodes: number;
    }
  | {
      kind: 'nodeStarted';
      runId: string;
      nodeUuid: string;
      nodeName: string;
      nodeType: string;
      parentNodeUuid: string | null;
    }
  | {
      kind: 'nodeCompleted';
      runId: string;
      nodeUuid: string;
      status: string;
      durationMs: number;
      parentNodeUuid: string | null;
    }
  | {
      kind: 'flowCompleted';
      runId: string;
      flowUuid: string;
      status: string;
      durationMs: number;
      completedNodes: number;
      error: string | null;
    }
  | {
      kind: 'flowCancelled';
      runId: string;
      reason: string;
    }
  | {
      kind: 'summary';
      runId: string;
      source: ExternalRunSource;
      flowFile: string | null;
      toolName: string | null;
      success: boolean;
      durationMs: number;
      error: string | null;
    };

/** `mpe://external-tool-call` 载荷（GUI 侧执行外部工具调用请求） */
export interface ExternalToolCallEvent {
  requestId: string;
  flowUuid: string | null;
  flowsDir: string | null;
  tool: string;
  arguments: Record<string, unknown>;
}

/** 回传给 Rust `external_tool_call_result` 命令的结果（与 ToolCallOutcome 对齐） */
export interface ExternalToolCallOutcome {
  ok: boolean;
  result?: unknown;
  error?: string | null;
}
