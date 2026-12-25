/**
 * 工作区状态管理
 * 维护工作区列表、当前激活工作区与数据目录；切换时更新 workspaceScope 并依次通知各 store 重置/重载。
 */

import { create } from 'zustand';
import {
  getWorkspaceState,
  createWorkspace as createWorkspaceService,
  updateWorkspace as updateWorkspaceService,
  switchWorkspace as switchWorkspaceService,
  deleteWorkspace as deleteWorkspaceService,
} from '@/services/tauri/workspace';
import {
  runWorkspaceChangeHandlers,
  setWorkspaceScope,
  type WorkspaceScope,
} from '@/lib/workspaceScope';
import type {
  CreateWorkspaceInput,
  UpdateWorkspacePathsInput,
  Workspace,
  WorkspaceState,
} from '@/types/workspace';

function formatErrorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

interface WorkspaceStoreState {
  activeWorkspaceId: string;
  workspaces: Workspace[];
  activeDataDir: string;
  isLoading: boolean;
  isSwitching: boolean;
  error: string | null;
}

interface WorkspaceStoreActions {
  load: () => Promise<void>;
  applyState: (state: WorkspaceState, notify?: boolean) => Promise<void>;
  switchWorkspace: (id: string) => Promise<void>;
  createWorkspace: (input: CreateWorkspaceInput) => Promise<Workspace>;
  updateActiveWorkspacePaths: (input: UpdateWorkspacePathsInput) => Promise<void>;
  deleteWorkspace: (id: string) => Promise<void>;
  getActiveWorkspace: () => Workspace | undefined;
  reset: () => void;
}

export type WorkspaceStore = WorkspaceStoreState & WorkspaceStoreActions;

const initialState: WorkspaceStoreState = {
  activeWorkspaceId: '',
  workspaces: [],
  activeDataDir: '',
  isLoading: false,
  isSwitching: false,
  error: null,
};

function buildScope(state: WorkspaceState): WorkspaceScope | null {
  const active = state.workspaces.find((w) => w.id === state.activeWorkspaceId);
  if (!active) return null;
  return {
    id: active.id,
    name: active.name,
    flowsDir: active.flowsDir,
    environmentsDir: active.environmentsDir,
    reportsDir: active.reportsDir,
    dataDir: state.activeDataDir,
  };
}

export const useWorkspaceStore = create<WorkspaceStore>((set, get) => ({
  ...initialState,

  load: async () => {
    set({ isLoading: true, error: null });
    try {
      const state = await getWorkspaceState();
      await get().applyState(state, false);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    } finally {
      set({ isLoading: false });
    }
  },

  applyState: async (state, notify = true) => {
    const scope = buildScope(state);
    setWorkspaceScope(scope);
    set({
      activeWorkspaceId: state.activeWorkspaceId,
      workspaces: state.workspaces,
      activeDataDir: state.activeDataDir,
      error: null,
    });
    if (notify && scope) {
      await runWorkspaceChangeHandlers(scope);
    }
  },

  switchWorkspace: async (id) => {
    if (id === get().activeWorkspaceId) return;
    set({ isSwitching: true, error: null });
    try {
      const state = await switchWorkspaceService(id);
      await get().applyState(state, true);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    } finally {
      set({ isSwitching: false });
    }
  },

  createWorkspace: async (input) => {
    const previousIds = new Set(get().workspaces.map((w) => w.id));
    try {
      const state = await createWorkspaceService(input);
      set({ workspaces: state.workspaces, error: null });
      const created = state.workspaces.find((w) => !previousIds.has(w.id));
      if (!created) {
        throw new Error('created workspace missing from response');
      }
      return created;
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    }
  },

  updateActiveWorkspacePaths: async (input) => {
    const id = get().activeWorkspaceId;
    if (!id) throw new Error('no active workspace');
    try {
      const state = await updateWorkspaceService(id, input);
      await get().applyState(state, true);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    }
  },

  deleteWorkspace: async (id) => {
    try {
      const state = await deleteWorkspaceService(id);
      set({
        workspaces: state.workspaces,
        activeWorkspaceId: state.activeWorkspaceId,
        activeDataDir: state.activeDataDir,
        error: null,
      });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    }
  },

  getActiveWorkspace: () => {
    const { workspaces, activeWorkspaceId } = get();
    return workspaces.find((w) => w.id === activeWorkspaceId);
  },

  reset: () => {
    setWorkspaceScope(null);
    set(initialState);
  },
}));
