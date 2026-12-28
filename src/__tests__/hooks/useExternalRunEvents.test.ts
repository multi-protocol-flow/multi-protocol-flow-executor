/**
 * useExternalRunEvents Hook 测试
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { renderHook, waitFor } from '@testing-library/react';
import { useExternalRunEvents } from '@/hooks/useExternalRunEvents';
import { useExternalRunStore } from '@/stores/externalRun';

vi.mock('@/lib/platform', () => ({
  isTauriEnv: () => true,
}));

type EventHandler = (event: { payload: unknown }) => void;
const registeredHandlers = new Map<string, EventHandler>();

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, handler: EventHandler) => {
    registeredHandlers.set(event, handler);
    return Promise.resolve(() => {
      if (registeredHandlers.get(event) === handler) {
        registeredHandlers.delete(event);
      }
    });
  }),
}));

describe('useExternalRunEvents', () => {
  beforeEach(() => {
    useExternalRunStore.getState().reset();
    registeredHandlers.clear();
  });

  it('注册 mpe://mcp-telemetry 监听并写入 telemetry 摘要 run', async () => {
    renderHook(() => useExternalRunEvents());

    await waitFor(() => {
      expect(registeredHandlers.get('mpe://mcp-telemetry')).toBeDefined();
    });

    registeredHandlers.get('mpe://mcp-telemetry')!({
      payload: {
        event: 'mcp_tool_call',
        tool_name: 'delay_fixture',
        execution_id: 'exec-1',
        duration_ms: 80,
        success: true,
        timestamp: 10_000,
        flow_uuid: 'flow-1',
        flow_path: '/tmp/sync-delay.mpf',
      },
    });

    const run = useExternalRunStore.getState().runs['exec-1'];
    expect(run).toBeDefined();
    expect(run.source).toBe('mcp');
    expect(run.status).toBe('success');
    expect(run.flowUuid).toBe('flow-1');
    expect(run.toolName).toBe('delay_fixture');
  });

  it('注册 mpe://external-run-event 监听并写入节点级事件', async () => {
    renderHook(() => useExternalRunEvents());

    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-run-event')).toBeDefined();
    });

    const handler = registeredHandlers.get('mpe://external-run-event')!;
    handler({
      payload: {
        kind: 'flowStarted',
        runId: 'run-1',
        source: 'cli',
        flowFile: '/tmp/sync-delay.mpf',
        flowUuid: 'flow-1',
        flowName: 'Sync Delay',
        totalNodes: 2,
      },
    });
    handler({
      payload: {
        kind: 'nodeStarted',
        runId: 'run-1',
        nodeUuid: 'n1',
        nodeName: 'Delay',
        nodeType: 'flow:delay',
        parentNodeUuid: null,
      },
    });

    const run = useExternalRunStore.getState().runs['run-1'];
    expect(run.flowName).toBe('Sync Delay');
    expect(run.nodeStatuses.n1).toBe('running');
  });

  it('卸载时取消两个事件监听', async () => {
    const { unmount } = renderHook(() => useExternalRunEvents());

    await waitFor(() => {
      expect(registeredHandlers.get('mpe://mcp-telemetry')).toBeDefined();
      expect(registeredHandlers.get('mpe://external-run-event')).toBeDefined();
    });

    unmount();

    await waitFor(() => {
      expect(registeredHandlers.get('mpe://mcp-telemetry')).toBeUndefined();
      expect(registeredHandlers.get('mpe://external-run-event')).toBeUndefined();
    });
  });
});
