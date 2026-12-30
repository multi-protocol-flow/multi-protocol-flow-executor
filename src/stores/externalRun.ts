/**
 * 外部运行状态（CLI `mpe run` / MCP 工具执行 → GUI 只读展示）
 *
 * 与 GUI 内部执行状态（`useExecutionStore`）完全隔离：
 * - 横幅展示最近一次外部运行（同名工具调用汇总事件按 runId 合并）；
 * - 画布节点高亮读取当前流程匹配的外部 run 的 nodeStatuses。
 */
import { create } from 'zustand';
import type {
  ExternalNodeStatus,
  ExternalRunEventPayload,
  ExternalRunSource,
  ExternalRunState,
  McpTelemetryPayload,
} from '@/types';

/** 最多保留的外部运行条数 */
export const MAX_EXTERNAL_RUNS = 5;

interface ExternalRunStore {
  runs: Record<string, ExternalRunState>;
  /** runId 列表，旧 → 新 */
  order: string[];
  handleTelemetry: (p: McpTelemetryPayload) => void;
  handleExternalRunEvent: (p: ExternalRunEventPayload) => void;
  dismiss: (runId: string) => void;
  dismissForFlow: (flowUuid: string) => void;
  reset: () => void;
}

interface RunSlice {
  runs: Record<string, ExternalRunState>;
  order: string[];
}

function makeRun(runId: string, patch: Partial<ExternalRunState>): ExternalRunState {
  return {
    runId,
    source: 'cli',
    flowUuid: null,
    flowName: null,
    flowFile: null,
    toolName: null,
    status: 'running',
    totalNodes: 0,
    completedNodes: 0,
    nodeStatuses: {},
    error: null,
    startedAt: Date.now(),
    finishedAt: null,
    durationMs: null,
    ...patch,
  };
}

/** 追加新 run 并按上限裁剪（优先丢弃最旧的已结束 run） */
function appendRun(
  slice: RunSlice,
  runId: string,
  patch: Partial<ExternalRunState>,
): RunSlice {
  const run = makeRun(runId, patch);
  const runs: Record<string, ExternalRunState> = { ...slice.runs, [runId]: run };
  let order = [...slice.order, runId];
  while (order.length > MAX_EXTERNAL_RUNS) {
    const oldestFinished = order.findIndex((id) => runs[id]?.status !== 'running');
    order.splice(oldestFinished === -1 ? 0 : oldestFinished, 1);
  }
  const kept: Record<string, ExternalRunState> = {};
  for (const id of order) {
    const existing = runs[id];
    if (existing) kept[id] = existing;
  }
  return { runs: kept, order };
}

/** 更新已有 run（不存在则新建） */
function upsertRun(
  slice: RunSlice,
  runId: string,
  patch: Partial<ExternalRunState>,
): RunSlice {
  const existing = slice.runs[runId];
  if (!existing) return appendRun(slice, runId, patch);
  return {
    runs: { ...slice.runs, [runId]: { ...existing, ...patch } },
    order: slice.order,
  };
}

/** 选择当前应展示的外部运行（优先当前流程、运行中、最新） */
export function selectVisibleExternalRun(
  runs: Record<string, ExternalRunState>,
  order: string[],
  flowUuid: string | null,
): ExternalRunState | null {
  if (order.length === 0) return null;
  const all = order
    .map((id) => runs[id])
    .filter((r): r is ExternalRunState => Boolean(r));
  if (all.length === 0) return null;
  const matched = flowUuid ? all.filter((r) => r.flowUuid === flowUuid) : [];
  const pool = matched.length > 0 ? matched : all;
  const running = pool.filter((r) => r.status === 'running');
  const candidates = running.length > 0 ? running : pool;
  return candidates[candidates.length - 1] ?? null;
}

function summaryPatchFromTelemetry(
  p: McpTelemetryPayload,
  existing: ExternalRunState | undefined,
): Partial<ExternalRunState> {
  const patch: Partial<ExternalRunState> = {
    source: 'mcp',
    toolName: p.tool_name,
    status: p.success ? 'success' : 'failed',
    error: p.error ?? null,
    durationMs: p.duration_ms,
    finishedAt: p.timestamp,
  };
  if (p.flow_uuid) patch.flowUuid = p.flow_uuid;
  if (p.flow_path) patch.flowFile = p.flow_path;
  if (!existing) {
    patch.flowUuid = p.flow_uuid ?? null;
    patch.flowFile = p.flow_path ?? null;
    patch.startedAt = p.timestamp - p.duration_ms;
  }
  return patch;
}

export const useExternalRunStore = create<ExternalRunStore>((set) => ({
  runs: {},
  order: [],

  handleTelemetry: (p) =>
    set((state) => {
      const existing = state.runs[p.execution_id];
      const patch = summaryPatchFromTelemetry(p, existing);
      return upsertRun(state, p.execution_id, patch);
    }),

  handleExternalRunEvent: (p) =>
    set((state) => {
      switch (p.kind) {
        case 'flowStarted':
          return upsertRun(state, p.runId, {
            source: p.source,
            flowUuid: p.flowUuid,
            flowName: p.flowName,
            flowFile: p.flowFile,
            totalNodes: p.totalNodes,
            status: 'running',
            completedNodes: 0,
            nodeStatuses: {},
            startedAt: Date.now(),
            finishedAt: null,
            durationMs: null,
            error: null,
          });

        case 'nodeStarted': {
          const existing = state.runs[p.runId];
          const nodeStatuses = {
            ...(existing?.nodeStatuses ?? {}),
            [p.nodeUuid]: 'running' as ExternalNodeStatus,
          };
          return upsertRun(state, p.runId, {
            source: existing?.source ?? ('cli' as ExternalRunSource),
            status: 'running',
            nodeStatuses,
          });
        }

        case 'nodeCompleted': {
          const existing = state.runs[p.runId];
          const nodeStatus: ExternalNodeStatus =
            p.status === 'success'
              ? 'success'
              : p.status === 'cancelled'
                ? 'cancelled'
                : 'failed';
          const previous = existing?.nodeStatuses[p.nodeUuid];
          const wasTerminal =
            previous === 'success' || previous === 'failed' || previous === 'cancelled';
          const increment = !p.parentNodeUuid && !wasTerminal ? 1 : 0;
          return upsertRun(state, p.runId, {
            source: existing?.source ?? ('cli' as ExternalRunSource),
            nodeStatuses: {
              ...(existing?.nodeStatuses ?? {}),
              [p.nodeUuid]: nodeStatus,
            },
            completedNodes: (existing?.completedNodes ?? 0) + increment,
          });
        }

        case 'flowCompleted': {
          const existing = state.runs[p.runId];
          // 嵌套子流程的 FlowCompleted（flowUuid 不匹配）忽略
          if (existing?.flowUuid && existing.flowUuid !== p.flowUuid) {
            return state;
          }
          return upsertRun(state, p.runId, {
            flowUuid: p.flowUuid,
            status: p.status === 'success' ? 'success' : 'failed',
            finishedAt: Date.now(),
            durationMs: p.durationMs,
            completedNodes: p.completedNodes,
            error: p.error,
          });
        }

        case 'flowCancelled':
          return upsertRun(state, p.runId, {
            status: 'cancelled',
            finishedAt: Date.now(),
          });

        case 'summary': {
          const existing = state.runs[p.runId];
          const patch: Partial<ExternalRunState> = {
            source: p.source,
            toolName: p.toolName,
            status: p.success ? 'success' : 'failed',
            error: p.error,
            durationMs: p.durationMs,
            finishedAt: Date.now(),
            flowFile: p.flowFile ?? existing?.flowFile ?? null,
          };
          if (!existing) {
            patch.startedAt = Date.now() - p.durationMs;
          }
          return upsertRun(state, p.runId, patch);
        }

        default:
          return state;
      }
    }),

  dismiss: (runId) =>
    set((state) => {
      if (!state.runs[runId]) return state;
      const runs = { ...state.runs };
      delete runs[runId];
      return { runs, order: state.order.filter((id) => id !== runId) };
    }),

  dismissForFlow: (flowUuid) =>
    set((state) => {
      const toRemove = state.order.filter((id) => state.runs[id]?.flowUuid === flowUuid);
      if (toRemove.length === 0) return state;
      const runs = { ...state.runs };
      for (const id of toRemove) delete runs[id];
      return { runs, order: state.order.filter((id) => !toRemove.includes(id)) };
    }),

  reset: () => set({ runs: {}, order: [] }),
}));
