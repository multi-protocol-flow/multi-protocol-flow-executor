/**
 * 工作区类型定义（与后端 workspace_registry 严格对齐，camelCase）
 */

/** 工作区配置：按项目隔离的目录集合 */
export interface Workspace {
  id: string;
  name: string;
  flowsDir: string;
  environmentsDir: string;
  reportsDir: string;
}

/** 当前工作区状态（后端快照 + 本机私有数据目录） */
export interface WorkspaceState {
  activeWorkspaceId: string;
  workspaces: Workspace[];
  activeDataDir: string;
}

/** 新建工作区输入 */
export interface CreateWorkspaceInput {
  name: string;
  flowsDir: string;
  environmentsDir?: string;
  reportsDir?: string;
}

/** 更新当前工作区路径输入 */
export interface UpdateWorkspacePathsInput {
  flowsDir: string;
  environmentsDir: string;
  reportsDir: string;
}
