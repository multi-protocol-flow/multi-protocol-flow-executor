/**
 * Tauri 工作区服务
 * 通过 IPC 调用后端工作区注册表命令（get/create/update/delete/switch）
 */

import { invoke } from '@tauri-apps/api/core';
import { isTauriEnv } from '@/lib/platform';
import { formatError } from './flow';
import {
  createWorkspace as mockCreateWorkspace,
  deleteWorkspace as mockDeleteWorkspace,
  getWorkspaceState as mockGetWorkspaceState,
  switchWorkspace as mockSwitchWorkspace,
  updateWorkspace as mockUpdateWorkspace,
} from './workspace.mock';
import type {
  CreateWorkspaceInput,
  UpdateWorkspacePathsInput,
  WorkspaceState,
} from '@/types/workspace';

async function invokeWorkspace<T>(
  command: string,
  args?: Record<string, unknown>
): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw formatError(error, command);
  }
}

/** 获取当前工作区状态（含工作区列表与数据目录） */
export async function getWorkspaceState(): Promise<WorkspaceState> {
  if (!isTauriEnv()) {
    return mockGetWorkspaceState();
  }
  return invokeWorkspace<WorkspaceState>('get_workspace_state');
}

/** 新建工作区（不切换激活工作区） */
export async function createWorkspace(input: CreateWorkspaceInput): Promise<WorkspaceState> {
  if (!isTauriEnv()) {
    return mockCreateWorkspace(input);
  }
  return invokeWorkspace<WorkspaceState>('create_workspace', {
    name: input.name,
    flowsDir: input.flowsDir,
    environmentsDir: input.environmentsDir,
    reportsDir: input.reportsDir,
  });
}

/** 更新指定工作区的路径 */
export async function updateWorkspace(
  id: string,
  input: UpdateWorkspacePathsInput
): Promise<WorkspaceState> {
  if (!isTauriEnv()) {
    return mockUpdateWorkspace(id, input);
  }
  return invokeWorkspace<WorkspaceState>('update_workspace', {
    id,
    flowsDir: input.flowsDir,
    environmentsDir: input.environmentsDir,
    reportsDir: input.reportsDir,
  });
}

/** 切换激活工作区 */
export async function switchWorkspace(id: string): Promise<WorkspaceState> {
  if (!isTauriEnv()) {
    return mockSwitchWorkspace(id);
  }
  return invokeWorkspace<WorkspaceState>('switch_workspace', { id });
}

/** 删除工作区注册项（不删除磁盘文件） */
export async function deleteWorkspace(id: string): Promise<WorkspaceState> {
  if (!isTauriEnv()) {
    return mockDeleteWorkspace(id);
  }
  return invokeWorkspace<WorkspaceState>('delete_workspace', { id });
}
