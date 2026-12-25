/**
 * 设置状态管理
 * 使用 Zustand 管理设置状态，自动检测 Tauri 环境
 */

import { create } from 'zustand';
import type { SettingsStore, ThemeMode, Locale } from '@/types/settings';
import { switchLocale } from '@/i18n';
import { isTauriEnv } from '@/lib/platform';
import { notifyError } from '@/lib/notify';
import { getLL } from '@/i18n/i18n-lazy';
import { DEFAULT_MCP_PORT } from '@/types/mcp';
import { useWorkspaceStore } from '@/stores/workspace';
import { getWorkspaceScope, onWorkspaceChanged } from '@/lib/workspaceScope';

// 检测是否在 Tauri 环境中

// 动态导入服务
async function getSettingsService() {
  if (isTauriEnv()) {
    return import('@/services/tauri/settings');
  }
  return import('@/services/tauri/settings.mock');
}

/**
 * 格式化错误信息
 */
function formatErrorMessage(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export const useSettingsStore = create<SettingsStore>((set, get) => ({
  reportDir: '',
  logDir: '',
  flowsDir: '',
  environmentsDir: '',
  pluginDir: undefined,
  pluginRegistryUrl: undefined,
  defaultExecutionTimeoutMs: undefined,
  pluginMaxConcurrency: undefined,
  pluginQueueCapacity: undefined,
  defaultIngressPort: 9527,
  defaultMcpPort: DEFAULT_MCP_PORT,
  execEnabled: false,
  execAllowShell: false,
  execAllowedPrograms: [],
  theme: 'system' as ThemeMode,
  locale: 'en-US' as Locale,
  aiProviders: [],
  activeAiProviderId: null,
  aiEnabled: true,
  aiWindowMode: 'dock',
  aiCustomSystemPrompt: undefined,
  aiMaxIterations: 20,
  autoCheckUpdate: true,
  includePrerelease: false,
  ignoredVersions: [],
  isLoading: true,
  error: null,
  loadSettings: async () => {
    set({ isLoading: true, error: null });
    try {
      const service = await getSettingsService();
      const settings = await service.loadSettings();
      if (!useWorkspaceStore.getState().activeWorkspaceId) {
        await useWorkspaceStore.getState().load();
      }
      const wsState = useWorkspaceStore.getState();
      const activeWorkspace = wsState.workspaces.find((w) => w.id === wsState.activeWorkspaceId);
      set({
        reportDir: activeWorkspace?.reportsDir ?? '',
        logDir: settings.logDir,
        flowsDir: activeWorkspace?.flowsDir ?? '',
        environmentsDir: activeWorkspace?.environmentsDir ?? '',
        pluginDir: settings.pluginDir,
        pluginRegistryUrl: settings.pluginRegistryUrl,
        defaultExecutionTimeoutMs: settings.defaultExecutionTimeoutMs,
        pluginMaxConcurrency: settings.pluginMaxConcurrency,
        pluginQueueCapacity: settings.pluginQueueCapacity,
        defaultIngressPort: settings.defaultIngressPort ?? 9527,
        defaultMcpPort: settings.defaultMcpPort ?? DEFAULT_MCP_PORT,
        execEnabled: settings.execEnabled ?? false,
        execAllowShell: settings.execAllowShell ?? false,
        execAllowedPrograms: settings.execAllowedPrograms ?? [],
        theme: settings.theme,
        locale: settings.locale,
        aiProviders: settings.aiProviders ?? [],
        activeAiProviderId: settings.activeAiProviderId ?? null,
        aiEnabled: settings.aiEnabled ?? true,
        aiWindowMode: settings.aiWindowMode ?? 'dock',
        aiCustomSystemPrompt: settings.aiCustomSystemPrompt,
        aiMaxIterations: settings.aiMaxIterations ?? 20,
        autoCheckUpdate: settings.autoCheckUpdate ?? true,
        includePrerelease: settings.includePrerelease ?? false,
        ignoredVersions: settings.ignoredVersions ?? [],
        isLoading: false,
      });
    } catch (e) {
      set({
        error: formatErrorMessage(e),
        isLoading: false,
      });
    }
  },

  setReportDir: async (dir: string) => {
    try {
      const scope = getWorkspaceScope();
      if (!scope) throw new Error('no active workspace');
      await useWorkspaceStore.getState().updateActiveWorkspacePaths({
        flowsDir: scope.flowsDir,
        environmentsDir: scope.environmentsDir,
        reportsDir: dir,
      });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setLogDir: async (dir: string) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ logDir: dir });
      set({ logDir: dir });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setFlowsDir: async (dir: string) => {
    try {
      const scope = getWorkspaceScope();
      if (!scope) throw new Error('no active workspace');
      const normalize = (p: string) => p.replace(/[\\/]+$/, '');
      const oldFlows = normalize(scope.flowsDir);
      const env = normalize(scope.environmentsDir);
      const envDerived = env === `${oldFlows}/environments` || env === `${oldFlows}\\environments`;
      await useWorkspaceStore.getState().updateActiveWorkspacePaths({
        flowsDir: dir,
        environmentsDir: envDerived ? '' : scope.environmentsDir,
        reportsDir: scope.reportsDir,
      });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setEnvironmentsDir: async (dir: string) => {
    try {
      const scope = getWorkspaceScope();
      if (!scope) throw new Error('no active workspace');
      await useWorkspaceStore.getState().updateActiveWorkspacePaths({
        flowsDir: scope.flowsDir,
        environmentsDir: dir,
        reportsDir: scope.reportsDir,
      });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setPluginDir: async (dir: string) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ pluginDir: dir });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    }
  },

  setPluginRegistryUrl: async (url: string) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ pluginRegistryUrl: url });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      throw e;
    }
  },

  setTheme: async (theme: ThemeMode) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ theme });
      set({ theme });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setLocale: async (locale: Locale) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ locale });
      switchLocale(locale);
      set({ locale });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },
  setDefaultExecutionTimeoutMs: async (ms: number) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ defaultExecutionTimeoutMs: ms });
      set({ defaultExecutionTimeoutMs: ms });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setPluginMaxConcurrency: async (concurrency: number) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ pluginMaxConcurrency: concurrency });
      set({ pluginMaxConcurrency: concurrency });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setPluginQueueCapacity: async (capacity: number) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ pluginQueueCapacity: capacity });
      set({ pluginQueueCapacity: capacity });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },
  setDefaultIngressPort: async (port: number) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ defaultIngressPort: port });
      set({ defaultIngressPort: port });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setDefaultMcpPort: async (port: number) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ defaultMcpPort: port });
      set({ defaultMcpPort: port });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setExecEnabled: async (enabled: boolean) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ execEnabled: enabled });
      set({ execEnabled: enabled });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setExecAllowShell: async (allowShell: boolean) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ execAllowShell: allowShell });
      set({ execAllowShell: allowShell });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setExecAllowedPrograms: async (programs: string[]) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ execAllowedPrograms: programs });
      set({ execAllowedPrograms: programs });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  openReportDir: async () => {
    try {
      const service = await getSettingsService();
      await service.openDirectory(get().reportDir);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      notifyError(getLL().execution.toast.open_dir_failed(), e, { category: 'Settings' });
    }
  },

  openLogDir: async () => {
    try {
      const service = await getSettingsService();
      await service.openDirectory(get().logDir);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      notifyError(getLL().execution.toast.open_dir_failed(), e, { category: 'Settings' });
    }
  },

  openFlowsDir: async () => {
    try {
      const service = await getSettingsService();
      await service.openDirectory(get().flowsDir);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      notifyError(getLL().execution.toast.open_dir_failed(), e, { category: 'Settings' });
    }
  },
  openEnvironmentsDir: async () => {
    try {
      const service = await getSettingsService();
      const current = get().environmentsDir;
      const targetDir = current && current.trim() !== ''
        ? current
        : `${get().flowsDir}/environments`;
      await service.openDirectory(targetDir);
    } catch (e) {
      set({ error: formatErrorMessage(e) });
      notifyError(getLL().execution.toast.open_dir_failed(), e, { category: 'Settings' });
    }
  },
  setAiProviders: async (providers) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ aiProviders: providers });
      set({ aiProviders: providers });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setActiveAiProviderId: async (id) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ activeAiProviderId: id });
      set({ activeAiProviderId: id });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setAiEnabled: async (enabled) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ aiEnabled: enabled });
      set({ aiEnabled: enabled });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setAiWindowMode: async (mode) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ aiWindowMode: mode });
      set({ aiWindowMode: mode });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setAiCustomSystemPrompt: async (prompt) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ aiCustomSystemPrompt: prompt });
      set({ aiCustomSystemPrompt: prompt });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },
  setAiMaxIterations: async (max) => {
    const rounded = Math.round(max);
    const clamped = Math.max(5, Math.min(100, Number.isNaN(rounded) ? 20 : rounded));
    try {
      const service = await getSettingsService();
      await service.saveSettings({ aiMaxIterations: clamped });
      set({ aiMaxIterations: clamped });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },


  setAutoCheckUpdate: async (enabled) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ autoCheckUpdate: enabled });
      set({ autoCheckUpdate: enabled });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  setIncludePrerelease: async (enabled) => {
    try {
      const service = await getSettingsService();
      await service.saveSettings({ includePrerelease: enabled });
      set({ includePrerelease: enabled });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },

  addIgnoredVersion: async (version) => {
    try {
      const current = get().ignoredVersions ?? [];
      if (current.includes(version)) return;
      const updated = [...current, version];
      const service = await getSettingsService();
      await service.saveSettings({ ignoredVersions: updated });
      set({ ignoredVersions: updated });
    } catch (e) {
      set({ error: formatErrorMessage(e) });
    }
  },
}));

onWorkspaceChanged((scope) => {
  useSettingsStore.setState({
    flowsDir: scope.flowsDir,
    environmentsDir: scope.environmentsDir,
    reportDir: scope.reportsDir,
  });
});
