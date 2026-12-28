/**
 * externalRun store 测试
 */
import { describe, it, expect, beforeEach } from 'vitest';
import {
  selectVisibleExternalRun,
  useExternalRunStore,
  MAX_EXTERNAL_RUNS,
} from '@/stores/externalRun';
import type { ExternalRunEventPayload, McpTelemetryPayload } from '@/types';

const store = () => useExternalRunStore.getState();

function telemetry(overrides: Partial<McpTelemetryPayload> = {}): McpTelemetryPayload {
  return {
    event: 'mcp_tool_call',
    tool_name: 'delay_fixture',
    execution_id: 'run-tel-1',
    duration_ms: 50,
    success: true,
    timestamp: 1_000,
    ...overrides,
  };
}

function event(payload: ExternalRunEventPayload): void {
  store().handleExternalRunEvent(payload);
}

describe('externalRun store', () => {
  beforeEach(() => {
    useExternalRunStore.getState().reset();
  });

  it('handleTelemetry 新建 run 并记录流程字段', () => {
    store().handleTelemetry(
      telemetry({
        flow_uuid: 'flow-1',
        flow_path: '/tmp/flow.mpf',
        duration_ms: 120,
        timestamp: 2000,
      }),
    );

    const run = store().runs['run-tel-1'];
    expect(run).toBeDefined();
    expect(run.source).toBe('mcp');
    expect(run.flowUuid).toBe('flow-1');
    expect(run.flowFile).toBe('/tmp/flow.mpf');
    expect(run.toolName).toBe('delay_fixture');
    expect(run.status).toBe('success');
    expect(run.durationMs).toBe(120);
    expect(run.startedAt).toBe(1880);
    expect(run.finishedAt).toBe(2000);
    expect(store().order).toEqual(['run-tel-1']);
  });

  it('handleTelemetry 合并同 runId 时保留已有节点状态与流程名', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-1',
      source: 'mcp',
      flowFile: '/tmp/a.mpf',
      flowUuid: 'flow-1',
      flowName: 'Flow One',
      totalNodes: 2,
    });
    event({
      kind: 'nodeStarted',
      runId: 'run-1',
      nodeUuid: 'n1',
      nodeName: 'N1',
      nodeType: 'entry',
      parentNodeUuid: null,
    });
    store().handleTelemetry(
      telemetry({
        execution_id: 'run-1',
        tool_name: 'flow_one',
        success: false,
        error: 'boom',
        duration_ms: 300,
        timestamp: 5000,
      }),
    );

    const run = store().runs['run-1'];
    expect(run.flowUuid).toBe('flow-1');
    expect(run.flowName).toBe('Flow One');
    expect(run.nodeStatuses.n1).toBe('running');
    expect(run.totalNodes).toBe(2);
    expect(run.toolName).toBe('flow_one');
    expect(run.status).toBe('failed');
    expect(run.error).toBe('boom');
    expect(run.durationMs).toBe(300);
    expect(run.finishedAt).toBe(5000);
  });

  it('flowStarted → nodeStarted → nodeCompleted → flowCompleted 状态链', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-1',
      source: 'cli',
      flowFile: '/tmp/a.mpf',
      flowUuid: 'flow-1',
      flowName: 'Flow One',
      totalNodes: 2,
    });
    expect(store().runs['run-1'].status).toBe('running');

    event({
      kind: 'nodeStarted',
      runId: 'run-1',
      nodeUuid: 'n1',
      nodeName: 'N1',
      nodeType: 'entry',
      parentNodeUuid: null,
    });
    expect(store().runs['run-1'].nodeStatuses.n1).toBe('running');

    event({
      kind: 'nodeCompleted',
      runId: 'run-1',
      nodeUuid: 'n1',
      status: 'success',
      durationMs: 12,
      parentNodeUuid: null,
    });
    expect(store().runs['run-1'].nodeStatuses.n1).toBe('success');
    expect(store().runs['run-1'].completedNodes).toBe(1);

    // 重复事件不重复计数
    event({
      kind: 'nodeCompleted',
      runId: 'run-1',
      nodeUuid: 'n1',
      status: 'success',
      durationMs: 12,
      parentNodeUuid: null,
    });
    expect(store().runs['run-1'].completedNodes).toBe(1);

    // 嵌套子流程节点不算顶层完成数
    event({
      kind: 'nodeCompleted',
      runId: 'run-1',
      nodeUuid: 'sub-n1',
      status: 'failed',
      durationMs: 5,
      parentNodeUuid: 'sub-1',
    });
    expect(store().runs['run-1'].completedNodes).toBe(1);
    expect(store().runs['run-1'].nodeStatuses['sub-n1']).toBe('failed');

    event({
      kind: 'flowCompleted',
      runId: 'run-1',
      flowUuid: 'flow-1',
      status: 'failed',
      durationMs: 100,
      completedNodes: 2,
      error: 'boom',
    });
    const run = store().runs['run-1'];
    expect(run.status).toBe('failed');
    expect(run.durationMs).toBe(100);
    expect(run.completedNodes).toBe(2);
    expect(run.error).toBe('boom');
    expect(run.finishedAt).not.toBeNull();
  });

  it('忽略嵌套子流程的 flowCompleted（flowUuid 不匹配）', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-1',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-1',
      flowName: 'Flow One',
      totalNodes: 1,
    });
    event({
      kind: 'flowCompleted',
      runId: 'run-1',
      flowUuid: 'nested-flow',
      status: 'success',
      durationMs: 999,
      completedNodes: 9,
      error: null,
    });
    const run = store().runs['run-1'];
    expect(run.status).toBe('running');
    expect(run.durationMs).toBeNull();
    expect(run.completedNodes).toBe(0);
  });

  it('summary 事件合并到已有 run 且不覆盖节点状态', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-2',
      source: 'mcp',
      flowFile: '/tmp/b.mpf',
      flowUuid: 'flow-2',
      flowName: 'Flow Two',
      totalNodes: 1,
    });
    event({
      kind: 'nodeStarted',
      runId: 'run-2',
      nodeUuid: 'n2',
      nodeName: 'N2',
      nodeType: 'script',
      parentNodeUuid: null,
    });
    event({
      kind: 'summary',
      runId: 'run-2',
      source: 'mcp',
      flowFile: '/tmp/b.mpf',
      toolName: 'flow_two',
      success: true,
      durationMs: 42,
      error: null,
    });

    const run = store().runs['run-2'];
    expect(run.flowName).toBe('Flow Two');
    expect(run.nodeStatuses.n2).toBe('running');
    expect(run.toolName).toBe('flow_two');
    expect(run.status).toBe('success');
    expect(run.durationMs).toBe(42);
  });

  it('flowCancelled 标记取消并保留 run', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-3',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-3',
      flowName: 'Flow Three',
      totalNodes: 1,
    });
    event({ kind: 'flowCancelled', runId: 'run-3', reason: 'user' });
    const run = store().runs['run-3'];
    expect(run.status).toBe('cancelled');
    expect(run.finishedAt).not.toBeNull();
  });

  it('selectVisibleExternalRun 优先当前流程、运行中、最新，无匹配时回退到最新', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-a',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-a',
      flowName: 'A',
      totalNodes: 1,
    });
    event({
      kind: 'flowCompleted',
      runId: 'run-a',
      flowUuid: 'flow-a',
      status: 'success',
      durationMs: 10,
      completedNodes: 1,
      error: null,
    });
    event({
      kind: 'flowStarted',
      runId: 'run-b',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-b',
      flowName: 'B',
      totalNodes: 1,
    });

    const state = store();
    expect(selectVisibleExternalRun(state.runs, state.order, 'flow-a')?.runId).toBe('run-a');
    expect(selectVisibleExternalRun(state.runs, state.order, 'flow-b')?.runId).toBe('run-b');
    // 当前流程无外部运行时显示最新一条
    expect(selectVisibleExternalRun(state.runs, state.order, 'flow-unknown')?.runId).toBe('run-b');
    // 无当前流程时优先运行中的 run
    expect(selectVisibleExternalRun(state.runs, state.order, null)?.runId).toBe('run-b');
    expect(selectVisibleExternalRun({}, [], 'flow-a')).toBeNull();
  });

  it('dismiss 与 dismissForFlow 移除对应 run', () => {
    event({
      kind: 'flowStarted',
      runId: 'run-a',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-a',
      flowName: 'A',
      totalNodes: 1,
    });
    event({
      kind: 'flowStarted',
      runId: 'run-b',
      source: 'cli',
      flowFile: null,
      flowUuid: 'flow-b',
      flowName: 'B',
      totalNodes: 1,
    });
    store().dismiss('run-a');
    expect(store().runs['run-a']).toBeUndefined();
    expect(store().order).toEqual(['run-b']);

    store().dismissForFlow('flow-b');
    expect(store().runs['run-b']).toBeUndefined();
    expect(store().order).toEqual([]);
  });

  it('最多保留 5 条 run，超出时丢弃最旧的已结束 run', () => {
    for (let i = 1; i <= MAX_EXTERNAL_RUNS + 1; i++) {
      store().handleTelemetry(telemetry({ execution_id: `run-${i}`, success: true }));
    }
    expect(store().order.length).toBe(MAX_EXTERNAL_RUNS);
    expect(store().runs['run-1']).toBeUndefined();
    expect(store().runs[`run-${MAX_EXTERNAL_RUNS + 1}`]).toBeDefined();
  });

  it('reset 清空全部状态', () => {
    store().handleTelemetry(telemetry());
    store().reset();
    expect(store().runs).toEqual({});
    expect(store().order).toEqual([]);
  });
});
