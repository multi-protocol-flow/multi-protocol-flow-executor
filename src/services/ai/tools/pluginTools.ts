/**
 * AI Protocol & Extension Plugin Tools
 */

import { usePluginsStore } from '@/stores/plugins';
import { useSettingsStore } from '@/stores/settings';

export const pluginToolHandlers = {
  async list_plugins() {
    const pluginsStore = usePluginsStore.getState();
    await pluginsStore.loadInstalled();

    const installed = pluginsStore.installed || [];

    return {
      success: true,
      count: installed.length,
      installed: installed.map((p) => ({
        name: p.name,
        version: p.version,
        description: p.description,
        path: p.path,
        status: p.status,
        error: p.error,
      })),
    };
  },

  async install_marketplace_plugin(args: {
    plugin_name: string;
    version?: string;
    marketplace_url?: string;
  }) {
    const pluginsStore = usePluginsStore.getState();
    const settingsStore = useSettingsStore.getState();

    const url =
      args.marketplace_url ||
      settingsStore.pluginRegistryUrl ||
      'https://multi-protocol-flow.github.io/mpe-plugin-registry';

    await pluginsStore.installMarketplacePlugin(
      url,
      args.plugin_name,
      args.version,
      true,
    );

    return {
      success: true,
      plugin_name: args.plugin_name,
      version: args.version || 'latest',
      message: `Plugin "${args.plugin_name}" installed successfully.`,
    };
  },
};
