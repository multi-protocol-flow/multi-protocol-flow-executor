/**
 * Settings Mock 服务测试
 */
import { describe, it, expect, beforeEach } from 'vitest';
import {
  loadSettings,
  saveSettings,
  selectDirectory,
  openDirectory,
  saveCsvTemplate,
} from '@/services/tauri/settings.mock';
import { revealItemInDir } from '@/services/tauri/settings';

// Mock localStorage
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

describe('Settings Mock Service', () => {
  beforeEach(() => {
    localStorageMock.clear();
  });

  describe('loadSettings', () => {
    it('返回默认设置（无存储数据时）', async () => {
      const settings = await loadSettings();

      expect(settings.logDir).toBe('~/.app/logs/');
    });

    it('返回已存储的全局设置', async () => {
      localStorageMock.setItem('app-settings', JSON.stringify({
        logDir: '/custom/logs/',
      }));

      const settings = await loadSettings();

      expect(settings.logDir).toBe('/custom/logs/');
    });

    it('忽略旧的路径字段，仅保留全局 logDir', async () => {
      localStorageMock.setItem('app-settings', JSON.stringify({
        reportDir: '/custom/reports/',
        flowsDir: '/custom/flows/',
      }));

      const settings = await loadSettings();

      expect(Object.prototype.hasOwnProperty.call(settings, 'reportDir')).toBe(false);
      expect(Object.prototype.hasOwnProperty.call(settings, 'flowsDir')).toBe(false);
      expect(settings.logDir).toBe('~/.app/logs/');
    });

    it('处理无效 JSON', async () => {
      localStorageMock.setItem('app-settings', 'invalid-json');

      const settings = await loadSettings();

      expect(settings.logDir).toBe('~/.app/logs/');
    });
  });

  describe('saveSettings', () => {
    it('保存 logDir 设置', async () => {
      await saveSettings({ logDir: '/new/logs/' });

      const stored = JSON.parse(localStorageMock.getItem('app-settings') || '{}');
      expect(stored.logDir).toBe('/new/logs/');
    });

    it('合并现有设置', async () => {
      localStorageMock.setItem('app-settings', JSON.stringify({
        logDir: '/old/logs/',
      }));

      await saveSettings({ theme: 'dark' });

      const stored = JSON.parse(localStorageMock.getItem('app-settings') || '{}');
      expect(stored.logDir).toBe('/old/logs/');
      expect(stored.theme).toBe('dark');
    });
  });

  describe('selectDirectory', () => {
    it('返回 null（Mock 环境）', async () => {
      const result = await selectDirectory('/some/path/');
      expect(result).toBeNull();
    });
  });

  describe('openDirectory', () => {
    it('不抛出错误', async () => {
      await expect(openDirectory('/some/path/')).resolves.not.toThrow();
    });
  });

  describe('revealItemInDir', () => {
    it('在非 Tauri 环境下安全完成无错误', async () => {
      await expect(revealItemInDir('/some/path/flow.mpf')).resolves.not.toThrow();
    });
  });

  describe('saveCsvTemplate', () => {
    it('返回文件名（Mock 环境）', async () => {
      const result = await saveCsvTemplate('test.csv', 'name,value\nfoo,bar');
      expect(result).toBe('test.csv');
    });
  });
});
