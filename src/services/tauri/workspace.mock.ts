/**
 * 工作区 Mock 服务（浏览器/测试环境）
 * 持久化到 localStorage['mpe.mock.workspace']，默认路径与旧 settings mock 保持一致。
 */

import type {
  CreateWorkspaceInput,
  UpdateWorkspacePathsInput,
  Workspace,
  WorkspaceState,
} from '@/types/workspace';

const STORAGE_KEY = 'mpe.mock.workspace';
const MOCK_DATA_DIR = '~/.app/workspaces';

function defaultState(): WorkspaceState {
  return {
    activeWorkspaceId: 'default',
    workspaces: [
      {
        id: 'default',
        name: 'Default',
        flowsDir: '~/.app/flows/',
        environmentsDir: '~/.app/flows/environments',
        reportsDir: '~/.app/reports/',
      },
    ],
    activeDataDir: `${MOCK_DATA_DIR}/default`,
  };
}

function readState(): WorkspaceState {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as WorkspaceState;
      if (parsed && Array.isArray(parsed.workspaces) && parsed.workspaces.length > 0) {
        return parsed;
      }
    }
  } catch {
    // ignore malformed storage
  }
  return defaultState();
}

function withDataDir(state: WorkspaceState): WorkspaceState {
  return { ...state, activeDataDir: `${MOCK_DATA_DIR}/${state.activeWorkspaceId}` };
}

function writeState(state: WorkspaceState): WorkspaceState {
  const normalized = withDataDir(state);
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(normalized));
  } catch {
    // ignore storage failures
  }
  return normalized;
}

function deriveEnv(flowsDir: string): string {
  const trimmed = flowsDir.trim().replace(/[/\\]+$/, '');
  return `${trimmed}/environments`;
}

export async function getWorkspaceState(): Promise<WorkspaceState> {
  return withDataDir(readState());
}

export async function createWorkspace(input: CreateWorkspaceInput): Promise<WorkspaceState> {
  const name = input.name.trim();
  const flowsDir = input.flowsDir.trim();
  if (!name) throw new Error('workspace name cannot be empty');
  if (!flowsDir) throw new Error('flows directory cannot be empty');
  const state = readState();
  if (state.workspaces.some((w) => w.name.toLowerCase() === name.toLowerCase())) {
    throw new Error(`workspace name '${name}' already exists`);
  }
  const id = `ws-${Date.now().toString(36)}-${Math.floor(Math.random() * 1e6).toString(36)}`;
  const environmentsDir = input.environmentsDir?.trim() || deriveEnv(flowsDir);
  const reportsDir = input.reportsDir?.trim() || `${MOCK_DATA_DIR}/${id}/reports`;
  const workspace: Workspace = { id, name, flowsDir, environmentsDir, reportsDir };
  return writeState({ ...state, workspaces: [...state.workspaces, workspace] });
}

export async function updateWorkspace(
  id: string,
  input: UpdateWorkspacePathsInput
): Promise<WorkspaceState> {
  const state = readState();
  const index = state.workspaces.findIndex((w) => w.id === id);
  if (index < 0) throw new Error(`workspace '${id}' not found`);
  const flowsDir = input.flowsDir.trim();
  if (!flowsDir) throw new Error('flows directory cannot be empty');
  const existing = state.workspaces[index];
  const environmentsDir = input.environmentsDir.trim() || deriveEnv(flowsDir);
  const reportsDir = input.reportsDir.trim() || existing.reportsDir;
  const updated: Workspace = {
    ...existing,
    flowsDir,
    environmentsDir,
    reportsDir,
  };
  const workspaces = state.workspaces.map((w) => (w.id === id ? updated : w));
  return writeState({ ...state, workspaces });
}

export async function switchWorkspace(id: string): Promise<WorkspaceState> {
  const state = readState();
  if (!state.workspaces.some((w) => w.id === id)) {
    throw new Error(`workspace '${id}' not found`);
  }
  return writeState({ ...state, activeWorkspaceId: id });
}

export async function deleteWorkspace(id: string): Promise<WorkspaceState> {
  const state = readState();
  if (state.activeWorkspaceId === id) {
    throw new Error('cannot delete the active workspace');
  }
  if (state.workspaces.length === 1) {
    throw new Error('cannot delete the last workspace');
  }
  const workspaces = state.workspaces.filter((w) => w.id !== id);
  if (workspaces.length === state.workspaces.length) {
    throw new Error(`workspace '${id}' not found`);
  }
  return writeState({ ...state, workspaces });
}
