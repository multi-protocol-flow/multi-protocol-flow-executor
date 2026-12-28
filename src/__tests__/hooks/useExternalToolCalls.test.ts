/**
 * useExternalToolCalls Hook 测试
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { renderHook, waitFor } from '@testing-library/react';
import { useExternalToolCalls } from '@/hooks/useExternalToolCalls';
import { useFlowStore } from '@/stores/flow';
import type { Flow } from '@/types';

const { invokeMock, dispatchMock, listFlowsMock } = vi.hoisted(() => ({
  invokeMock: vi.fn().mockResolvedValue(undefined),
  dispatchMock: vi.fn(),
  listFlowsMock: vi.fn(),
}));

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

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock('@/services/ai/toolDispatcher', () => ({
  dispatchToolCall: (...args: unknown[]) => dispatchMock(...args),
}));

vi.mock('@/services/storage/flowStorage', () => ({
  flowStorage: {
    listFlows: (...args: unknown[]) => listFlowsMock(...args),
  },
}));

function makeFlow(uuid: string): Flow {
  return {
    uuid,
    name: `Flow ${uuid}`,
    initial_variables: {},
    nodes: [],
    connections: [],
  };
}

function seedFlowState(opts: {
  activeUuid: string;
  isDirty?: boolean;
  tabs?: Array<{ uuid: string; name: string; isDirty?: boolean }>;
}) {
  const flow = makeFlow(opts.activeUuid);
  useFlowStore.getState().reset();
  useFlowStore.setState({
    flow,
    activeTabUuid: opts.activeUuid,
    isDirty: opts.isDirty ?? false,
    tabs: (opts.tabs ?? []).map((t) => ({ ...t })),
    tabSessions: {},
  });
}

function meta(uuid: string, filePath: string) {
  return { uuid, name: `Flow ${uuid}`, filePath, updatedAt: 1, folderPath: '' };
}

async function fireAndWait(payload: Record<string, unknown>) {
  const handler = registeredHandlers.get('mpe://external-tool-call');
  expect(handler).toBeDefined();
  handler!({ payload });
  await waitFor(() => {
    expect(invokeMock).toHaveBeenCalledWith('external_tool_call_result', expect.anything());
  });
  return invokeMock.mock.calls[invokeMock.mock.calls.length - 1][1];
}

describe('useExternalToolCalls', () => {
  beforeEach(() => {
    registeredHandlers.clear();
    invokeMock.mockClear();
    dispatchMock.mockReset();
    listFlowsMock.mockReset();
    listFlowsMock.mockResolvedValue([meta('flow-1', '/repo/flows/f1.mpf')]);
  });

  it('正常编辑：调用工具、保存、回传成功结果', async () => {
    seedFlowState({ activeUuid: 'flow-1' });
    dispatchMock.mockImplementation(async (tool: string) => {
      if (tool === 'add_node') return { success: true, node_uuid: 'n1' };
      if (tool === 'save_current_flow') return { success: true };
      return { success: true };
    });

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-1',
      flowUuid: 'flow-1',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script', name: 'Sync Test' },
    });

    expect(dispatchMock).toHaveBeenNthCalledWith(1, 'add_node', {
      type: 'script',
      name: 'Sync Test',
    });
    expect(dispatchMock).toHaveBeenNthCalledWith(2, 'save_current_flow', {});
    expect(args).toEqual({
      requestId: 'req-1',
      outcome: { ok: true, result: { success: true, node_uuid: 'n1' } },
    });
  });

  it('目标流程未激活时先 open_flow 再执行', async () => {
    seedFlowState({ activeUuid: 'flow-0', tabs: [{ uuid: 'flow-0', name: 'Flow flow-0' }] });
    listFlowsMock.mockResolvedValue([
      meta('flow-0', '/repo/flows/f0.mpf'),
      meta('flow-1', '/repo/flows/f1.mpf'),
    ]);
    dispatchMock.mockImplementation(async (tool: string) => {
      if (tool === 'open_flow') return { success: true };
      if (tool === 'add_node') return { success: true, node_uuid: 'n1' };
      return { success: true };
    });

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-2',
      flowUuid: 'flow-1',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script' },
    });

    expect(dispatchMock).toHaveBeenNthCalledWith(1, 'open_flow', { uuid: 'flow-1' });
    expect(dispatchMock).toHaveBeenNthCalledWith(2, 'add_node', { type: 'script' });
    expect(dispatchMock).toHaveBeenNthCalledWith(3, 'save_current_flow', {});
    expect(args).toMatchObject({ requestId: 'req-2', outcome: { ok: true } });
  });

  it('当前流程有未保存修改时拒绝，不调用任何工具', async () => {
    seedFlowState({ activeUuid: 'flow-1', isDirty: true });

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-3',
      flowUuid: 'flow-1',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script' },
    });

    expect(dispatchMock).not.toHaveBeenCalled();
    expect(args.requestId).toBe('req-3');
    expect(args.outcome.ok).toBe(false);
    expect(args.outcome.error).toMatch(/unsaved changes/);
  });

  it('flowsDir 不包含目标流程时拒绝，不写文件', async () => {
    seedFlowState({ activeUuid: 'flow-1' });
    listFlowsMock.mockResolvedValue([meta('flow-1', '/other/dir/f1.mpf')]);

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-4',
      flowUuid: 'flow-1',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script' },
    });

    expect(dispatchMock).not.toHaveBeenCalled();
    expect(args.outcome.ok).toBe(false);
    expect(args.outcome.error).toMatch(/outside the requested flows directory/);
  });

  it('目标流程不存在于 GUI 目录时拒绝', async () => {
    seedFlowState({ activeUuid: 'flow-1' });
    listFlowsMock.mockResolvedValue([]);

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-5',
      flowUuid: 'flow-404',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script' },
    });

    expect(dispatchMock).not.toHaveBeenCalled();
    expect(args.outcome.ok).toBe(false);
    expect(args.outcome.error).toMatch(/not found in the MPE GUI flows directory/);
  });

  it('工具执行抛错时回传 ok:false 且不保存', async () => {
    seedFlowState({ activeUuid: 'flow-1' });
    dispatchMock.mockRejectedValue(new Error('node boom'));

    renderHook(() => useExternalToolCalls());
    await waitFor(() => {
      expect(registeredHandlers.get('mpe://external-tool-call')).toBeDefined();
    });

    const args = await fireAndWait({
      requestId: 'req-6',
      flowUuid: 'flow-1',
      flowsDir: '/repo/flows',
      tool: 'add_node',
      arguments: { type: 'script' },
    });

    expect(dispatchMock).toHaveBeenCalledTimes(1);
    expect(dispatchMock).toHaveBeenCalledWith('add_node', { type: 'script' });
    expect(args.outcome).toEqual({ ok: false, error: 'node boom' });
  });
});
