/**
 * AI Environment & Settings Management Tools
 */

import { useEnvironmentStore } from '@/stores/environment';
import { useSettingsStore } from '@/stores/settings';
import { environmentStorage } from '@/services/storage/environmentStorage';
import type { EnvironmentSet } from '@/types';
import type { ThemeMode, Locale } from '@/types/settings';

export const envAndSettingsToolHandlers = {
  async list_environments() {
    await useEnvironmentStore.getState().loadEnvironments();
    // `loadEnvironments` 会替换 store 状态，必须在 await 之后重新取快照，
    // 否则读到的是加载前的空列表。
    const envStore = useEnvironmentStore.getState();
    const envsWithVars: Array<{
      name: string;
      variable_count: number;
      variables: Record<string, unknown>;
      has_local_override: boolean;
    }> = [];

    for (const meta of envStore.environments) {
      // 只读共享的 base 文件：`loadEnvironment(name)` 会自动叠加 `.local.yaml`，
      // 把机器私有覆盖（常含密钥）回传给模型等于把密钥发给模型供应商。
      let variables: Record<string, unknown> = {};
      try {
        const baseEnv = await environmentStorage.loadEnvironment(meta.name, false);
        variables = baseEnv.variables || {};
      } catch {
        // base 文件缺失（例如仅存在 .local 覆盖）时退化为元数据
      }
      envsWithVars.push({
        name: meta.name,
        variable_count: Object.keys(variables).length,
        variables,
        has_local_override: meta.hasLocalOverride,
      });
    }

    return {
      success: true,
      active_environment: envStore.activeEnvironmentName,
      environments: envsWithVars,
    };
  },

  async set_environment_variable(args: {
    env_name: string;
    key: string;
    value: string;
  }) {
    const envStore = useEnvironmentStore.getState();
    let targetEnv: EnvironmentSet;
    try {
      // 与读取同理：必须显式取 base（isLocal=false）。若读取合并结果再写回 base，
      // `.local.yaml` 的私有值会被固化进会进 git 的共享环境文件。
      targetEnv = await environmentStorage.loadEnvironment(args.env_name, false);
    } catch {
      targetEnv = { name: args.env_name, variables: {} };
    }

    targetEnv.variables = {
      ...targetEnv.variables,
      [args.key]: args.value,
    };

    await envStore.saveEnvironment(targetEnv, false);

    return {
      success: true,
      env_name: args.env_name,
      key: args.key,
      value: args.value,
    };
  },

  async switch_active_environment(args: { env_name?: string | null }) {
    const envStore = useEnvironmentStore.getState();
    const targetName = args.env_name ? args.env_name : null;
    await envStore.setActiveEnvironment(targetName);

    return {
      success: true,
      active_environment: targetName,
    };
  },

  async update_theme_or_locale(args: {
    theme?: ThemeMode;
    locale?: Locale;
  }) {
    const settingsStore = useSettingsStore.getState();
    if (args.theme) {
      await settingsStore.setTheme(args.theme);
    }
    if (args.locale) {
      await settingsStore.setLocale(args.locale);
    }

    return {
      success: true,
      theme: args.theme || settingsStore.theme,
      locale: args.locale || settingsStore.locale,
    };
  },
};
