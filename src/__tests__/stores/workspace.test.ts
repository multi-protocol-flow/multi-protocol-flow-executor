/**
 * Workspace store 测试（使用工作区 mock 服务，浏览器环境）
 */
import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import { useWorkspaceStore } from '@/stores/workspace';
import {
  getWorkspaceScope,
  onWorkspaceChanged,
  setWorkspaceScope,
} from '@/lib/workspaceScope';

const localStorageMock = (() => {
  let store: Record<string, string> = {};
  return {
    getItem: (key: string) => store[key] || null,
    setItem: (key: string, value: string) => {
      store[key] = value;
    },
    removeItem: (key: string) => {
      delete store[key];
    },
    clear: () => {
      store = {};
    },
  };
})();

Object.defineProperty(window, 'localStorage', {
  value: localStorageMock,
});

let unsubscribers: Array<() => void> = [];

describe('WorkspaceStore', () => {
  beforeEach(() => {
    localStorageMock.clear();
    useWorkspaceStore.getState().reset();
    setWorkspaceScope(null);
    unsubscribers = [];
  });

  afterEach(() => {
    unsubscribers.forEach((off) => off());
    unsubscribers = [];
  });

  it('load 填充 store 与 workspaceScope', async () => {
    await useWorkspaceStore.getState().load();
    const state = useWorkspaceStore.getState();
    expect(state.activeWorkspaceId).toBe('default');
    expect(state.workspaces).toHaveLength(1);
    expect(state.activeDataDir).toBe('~/.app/workspaces/default');
    const scope = getWorkspaceScope();
    expect(scope?.id).toBe('default');
    expect(scope?.flowsDir).toBe('~/.app/flows/');
    expect(scope?.reportsDir).toBe('~/.app/reports/');
  });

  it('createWorkspace 返回新工作区且不切换', async () => {
    await useWorkspaceStore.getState().load();
    const created = await useWorkspaceStore.getState().createWorkspace({
      name: 'Project A',
      flowsDir: '/tmp/project-a/flows',
    });
    expect(created.name).toBe('Project A');
    expect(created.environmentsDir).toBe('/tmp/project-a/flows/environments');
    const state = useWorkspaceStore.getState();
    expect(state.workspaces).toHaveLength(2);
    expect(state.activeWorkspaceId).toBe('default');
  });

  it('switchWorkspace 依次执行已注册处理器并更新 scope', async () => {
    await useWorkspaceStore.getState().load();
    const created = await useWorkspaceStore.getState().createWorkspace({
      name: 'Project B',
      flowsDir: '/tmp/project-b/flows',
    });
    const calls: string[] = [];
    unsubscribers.push(
      onWorkspaceChanged(async (scope) => {
        await Promise.resolve();
        calls.push(`first:${scope.id}`);
      }),
      onWorkspaceChanged(() => {
        calls.push('second');
        throw new Error('handler failure');
      }),
      onWorkspaceChanged(() => {
        calls.push('third');
      })
    );

    await useWorkspaceStore.getState().switchWorkspace(created.id);

    expect(calls).toEqual([`first:${created.id}`, 'second', 'third']);
    expect(useWorkspaceStore.getState().activeWorkspaceId).toBe(created.id);
    expect(getWorkspaceScope()?.flowsDir).toBe('/tmp/project-b/flows');
  });

  it('updateActiveWorkspacePaths 更新路径并通知处理器', async () => {
    await useWorkspaceStore.getState().load();
    const scopes: string[] = [];
    unsubscribers.push(
      onWorkspaceChanged((scope) => {
        scopes.push(scope.reportsDir);
      })
    );

    await useWorkspaceStore.getState().updateActiveWorkspacePaths({
      flowsDir: '/tmp/new-flows',
      environmentsDir: '',
      reportsDir: '/tmp/new-reports',
    });

    const state = useWorkspaceStore.getState();
    expect(state.workspaces[0].flowsDir).toBe('/tmp/new-flows');
    expect(state.workspaces[0].environmentsDir).toBe('/tmp/new-flows/environments');
    expect(state.workspaces[0].reportsDir).toBe('/tmp/new-reports');
    expect(scopes).toEqual(['/tmp/new-reports']);
  });

  it('switchWorkspace 失败时设置 error 并抛出', async () => {
    await useWorkspaceStore.getState().load();
    await expect(
      useWorkspaceStore.getState().switchWorkspace('missing-id')
    ).rejects.toThrow("workspace 'missing-id' not found");
    expect(useWorkspaceStore.getState().error).toContain('not found');
    expect(useWorkspaceStore.getState().activeWorkspaceId).toBe('default');
  });

  it('deleteWorkspace 删除非激活工作区', async () => {
    await useWorkspaceStore.getState().load();
    const created = await useWorkspaceStore.getState().createWorkspace({
      name: 'Temp',
      flowsDir: '/tmp/temp-flows',
    });
    await useWorkspaceStore.getState().deleteWorkspace(created.id);
    expect(useWorkspaceStore.getState().workspaces.map((w) => w.id)).toEqual(['default']);
  });
});
