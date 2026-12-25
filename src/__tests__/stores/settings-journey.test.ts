/**
 * 设置端到端测试
 * 模拟用户完整操作流程（路径由工作区 mock 提供，全局设置走 app-settings）
 */
import { describe, it, expect, beforeEach } from 'vitest';
import { useSettingsStore } from '@/stores/settings';
import { useWorkspaceStore } from '@/stores/workspace';
import { setWorkspaceScope } from '@/lib/workspaceScope';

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

const DEFAULT_REPORT_DIR = '~/.app/reports/';
const DEFAULT_LOG_DIR = '~/.app/logs/';
const DEFAULT_FLOWS_DIR = '~/.app/flows/';
const STORAGE_KEY = 'app-settings';

function resetStores() {
  useWorkspaceStore.getState().reset();
  setWorkspaceScope(null);
  useSettingsStore.setState({
    reportDir: '',
    logDir: '',
    flowsDir: '',
    environmentsDir: '',
    isLoading: true,
    error: null,
  });
}

describe('Settings E2E', () => {
  beforeEach(() => {
    localStorageMock.clear();
    resetStores();
  });

  describe('首次启动显示默认目录', () => {
    it('路径来自默认工作区，logDir 来自全局设置', async () => {
      await useSettingsStore.getState().loadSettings();
      const state = useSettingsStore.getState();

      expect(state.reportDir).toBe(DEFAULT_REPORT_DIR);
      expect(state.flowsDir).toBe(DEFAULT_FLOWS_DIR);
      expect(state.environmentsDir).toBe('~/.app/flows/environments');
      expect(state.logDir).toBe(DEFAULT_LOG_DIR);
      expect(state.isLoading).toBe(false);
      expect(state.error).toBeNull();
    });
  });

  describe('修改目录后持久化到工作区', () => {
    it('reportDir 修改写入工作区 mock', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().setReportDir('/custom/reports/');

      expect(useSettingsStore.getState().reportDir).toBe('/custom/reports/');
      const stored = JSON.parse(localStorageMock.getItem('mpe.mock.workspace') || '{}');
      expect(stored.workspaces[0].reportsDir).toBe('/custom/reports/');
    });

    it('flowsDir 修改后环境目录跟随派生', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().setFlowsDir('/custom/flows/');

      expect(useSettingsStore.getState().flowsDir).toBe('/custom/flows/');
      expect(useSettingsStore.getState().environmentsDir).toBe('/custom/flows/environments');
    });

    it('logDir 修改仍写入全局 app-settings', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().setLogDir('/custom/logs/');

      expect(useSettingsStore.getState().logDir).toBe('/custom/logs/');
      const stored = JSON.parse(localStorageMock.getItem(STORAGE_KEY) || '{}');
      expect(stored.logDir).toBe('/custom/logs/');
    });

    it('多次修改 reportDir 只保留最后一次的值', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().setReportDir('/first/');
      await useSettingsStore.getState().setReportDir('/second/');
      await useSettingsStore.getState().setReportDir('/third/');

      const stored = JSON.parse(localStorageMock.getItem('mpe.mock.workspace') || '{}');
      expect(stored.workspaces[0].reportsDir).toBe('/third/');
    });
  });

  describe('重启后加载已保存设置', () => {
    it('重启后恢复工作区路径与全局 logDir', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().setReportDir('/saved/reports/');
      await useSettingsStore.getState().setLogDir('/saved/logs/');

      // 模拟重启：清空内存状态（保留 localStorage）
      resetStores();

      await useSettingsStore.getState().loadSettings();
      const state = useSettingsStore.getState();
      expect(state.reportDir).toBe('/saved/reports/');
      expect(state.logDir).toBe('/saved/logs/');
      expect(state.error).toBeNull();
    });

    it('localStorage 全局设置损坏时回退默认 logDir', async () => {
      localStorageMock.setItem(STORAGE_KEY, 'invalid json');

      await useSettingsStore.getState().loadSettings();

      expect(useSettingsStore.getState().logDir).toBe(DEFAULT_LOG_DIR);
      expect(useSettingsStore.getState().reportDir).toBe(DEFAULT_REPORT_DIR);
    });
  });

  describe('打开目录功能 (Mock)', () => {
    it('openReportDir / openLogDir 正常完成', async () => {
      await useSettingsStore.getState().loadSettings();
      await useSettingsStore.getState().openReportDir();
      await useSettingsStore.getState().openLogDir();
      expect(useSettingsStore.getState().error).toBeNull();
    });
  });
});
