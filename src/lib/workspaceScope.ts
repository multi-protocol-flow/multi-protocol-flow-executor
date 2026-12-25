/**
 * 工作区作用域
 *
 * 保存当前激活工作区的轻量信息，并提供跨 store 的切换通知。
 * 新功能需按工作区重置状态时，在模块加载时调用一次 onWorkspaceChanged 注册处理函数，
 * 无需修改切换逻辑本身。
 */

export interface WorkspaceScope {
  id: string;
  name: string;
  flowsDir: string;
  environmentsDir: string;
  reportsDir: string;
  dataDir: string;
}

type WorkspaceChangeHandler = (scope: WorkspaceScope) => void | Promise<void>;

let currentScope: WorkspaceScope | null = null;
const handlers = new Set<WorkspaceChangeHandler>();

/** 更新当前工作区作用域 */
export function setWorkspaceScope(scope: WorkspaceScope | null): void {
  currentScope = scope;
}

/** 读取当前工作区作用域 */
export function getWorkspaceScope(): WorkspaceScope | null {
  return currentScope;
}

/** 按工作区隔离 localStorage key；无作用域时保持旧 key（兼容测试） */
export function scopedStorageKey(base: string): string {
  return currentScope ? `${base}.${currentScope.id}` : base;
}

/** 注册工作区切换处理器 */
export function onWorkspaceChanged(handler: WorkspaceChangeHandler): () => void {
  handlers.add(handler);
  return () => {
    handlers.delete(handler);
  };
}

/** 顺序执行所有工作区切换处理器；单个失败不影响其余处理器 */
export async function runWorkspaceChangeHandlers(scope: WorkspaceScope): Promise<void> {
  for (const handler of Array.from(handlers)) {
    try {
      await handler(scope);
    } catch (error) {
      console.error('[workspace] change handler failed:', error);
    }
  }
}
