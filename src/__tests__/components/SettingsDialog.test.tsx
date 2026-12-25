import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/react';
import { SettingsDialog } from '@/components/settings/SettingsDialog';
import { PathSettingItem } from '@/components/settings/PathSettingItem';
import { useUIStore } from '@/stores/ui';
import { useSettingsStore } from '@/stores/settings';
import { Folder } from 'lucide-react';

// Mock getLL
vi.mock('@/i18n/i18n-lazy', () => ({
  getLL: () => ({
    settings: {
      dialog_title: () => '全局设置',
      dialog_desc: () => '管理外观主题、本地存储路径、AI 助手服务商及底层引擎性能参数',
      saved_badge: () => '已自动同步',
      tab_general: () => '常规与外观',
      tab_storage: () => '存储与路径',
      tab_ai: () => 'AI 助手模型',
      tab_engine: () => '引擎与性能',
      tab_network: () => '网络与网关',
      tab_mcp: () => 'MCP 服务治理',
      tab_local_exec: () => '本地命令',
      exec_enabled_desc: () => '关闭时 local:exec 节点一律返回 E_EXEC_DENIED',
      mcp_desc: () => '管理由宿主监管的 MCP 服务实例',
      network_desc: () => '管理网络与 Ingress 网关端口',
      ingress_gateway_port: () => '全局 Ingress 默认网关端口',
      ingress_gateway_port_desc: () => '共享网关默认端口',
      ingress_port_presets: () => '常用端口预设',
      ingress_route_format_label: () => '路由路径规范',
      ingress_url_preview: () => '网关访问路由地址预览',
      ingress_shared_mode_title: () => '共享网关模式',
      ingress_shared_mode_desc: () => '共享网关说明',
      ingress_custom_mode_title: () => '专属独立端口模式',
      ingress_custom_mode_desc: () => '独立端口说明',
      ingress_port_invalid: () => '端口无效',
      ingress_reset_default: () => '恢复默认 (9527)',
      mcp_gateway_port: () => '全局 MCP 共享网关端口',
      mcp_gateway_port_desc: () => '共享网关默认端口',
      mcp_port_invalid: () => '端口无效',
      mcp_reset_default: () => '恢复默认 (9528)',
      mcp_url_preview: () => 'MCP 访问端点预览',
      mcp_shared_mode_title: () => 'MCP 共享网关模式',
      mcp_shared_mode_desc: () => 'MCP 共享网关说明',
      mcp_dedicated_mode_title: () => 'MCP 专属独立端口模式',
      mcp_dedicated_mode_desc: () => 'MCP 独立端口说明',
      tab_shortcuts: () => '快捷键与手册',
      shortcuts_desc: () => '查看系统快捷键列表',
      tab_about: () => '关于与更新',
      about_desc: () => '查看系统版本信息',
      appearance: () => '外观主题',
      appearance_desc: () => '选择明暗模式',
      theme_light: () => '浅色',
      theme_dark: () => '暗黑',
      theme_system: () => '跟随系统',
      language: () => '语言',
      language_desc: () => '选择界面语言',
      config_file: () => '配置文件',
      config_file_desc: () => '持久化存储全局首选项',
      flows_dir: () => '流程保存目录',
      flows_dir_desc: () => '本地流程保存路径',
      environments_dir: () => '环境保存目录',
      environments_dir_desc: () => '全局环境配置文件保存路径',
      environments_dir_placeholder: (dir: unknown) => `默认跟随流程目录: ${dir}`,
      reports_dir: () => '报告目录',
      reports_dir_desc: () => '执行报告存储路径',
      logs_dir: () => '日志目录',
      logs_dir_desc: () => '应用日志存储路径',
      default_timeout: () => '节点默认执行超时',
      default_timeout_tip: () => '超时兜底',
      plugin_max_concurrency: () => '插件最大并发数',
      plugin_max_concurrency_tip: () => '并发请求数',
      plugin_queue_capacity: () => '插件通信队列容量',
      plugin_queue_capacity_tip: () => '队列深度',
      timeout_presets: () => '快捷预设',
      preset_recommended: () => '推荐',
      engine_desc: () => '引擎配置',
      plugins_manager_link: () => '打开插件管理',
      plugins_dir: () => '插件存储目录',
      plugins_dir_desc: () => '扩展插件保存路径',
      copy_path: () => '复制路径',
      path_copied: () => '路径已复制到剪贴板',
      copy_failed: () => '复制失败',
      open_file: () => '打开文件',
      open_in_folder: () => '打开所在目录',
      open_dir: () => '打开目录',
      select_dir: () => '选择目录',
      loading: () => '加载中...',
      not_set: () => '未设置',
      cache_and_reset: () => '本地缓存与引导重置',
      cache_and_reset_desc: () => '管理前端本地缓存',
      reset_welcome_title: () => '新手引导向导',
      reset_welcome_desc: () => '清除引导已完成标记',
      reset_welcome_btn: () => '重新体验引导',
      reset_welcome_success: () => '新手引导已重置并启动',
      clear_cache_title: () => '清空前端本地缓存',
      clear_cache_desc: () => '清理前端缓存',
      clear_cache_btn: () => '清空缓存',
      clear_cache_success: () => '本地缓存已成功清空',
      tab_layout: () => '标签栏布局',
      tab_layout_desc: () => '控制打开多个流程标签时的排布方式与换行策略',
      tab_mode_scroll: () => '单行滚动',
      tab_mode_scroll_desc: () => '超出时横向滚动，保持紧凑画布',
      tab_mode_wrap: () => '多行平铺',
      tab_mode_wrap_desc: () => '标签过多时自动折行，全部可见无需滚动',
      workspace_section_title: () => '工作区',
      workspace_current: () => '当前工作区',
      workspace_paths_note: () => '以下目录仅作用于当前工作区。',
      workspace_logs_note: () => '应用日志为全局共享，不随工作区切换。',
      workspace_new: () => '新建工作区',
      workspace_create_title: () => '新建工作区',
      workspace_create_desc: () => '工作区用于隔离流程文件、环境文件、执行报告和数据源连接。',
      workspace_name: () => '名称',
      workspace_name_placeholder: () => '例如：项目 A',
      workspace_flows_dir: () => '流程目录',
      workspace_create: () => '创建',
      workspace_delete: () => '删除',
      workspace_delete_confirm_title: () => '删除工作区？',
      workspace_delete_confirm_desc: () => '仅移除工作区配置，磁盘文件不会被删除。',
      workspace_delete_failed: () => '删除工作区失败',
      workspace_create_failed: () => '创建工作区失败',
      workspace_switch_failed: () => '切换工作区失败',
      workspace_dirty_title: () => '存在未保存的修改',
      workspace_dirty_desc: (names: unknown) => `切换工作区将丢弃以下流程的未保存修改：${names}`,
      workspace_discard_and_switch: () => '丢弃并切换',
      workspace_active_badge: () => '当前',
      workspace_switch_placeholder: () => '选择工作区',
      workspace_manage: () => '管理工作区',
      workspace_name_required: () => '工作区名称不能为空',
      workspace_flows_dir_required: () => '流程目录不能为空',
      workspace_switch_in_progress: () => '正在切换工作区...',
    },
    flow: {
      cancel: () => '取消',
    },
    ai: {
      settings: {
        title: () => 'AI Provider 配置',
        description: () => '配置大模型服务商',
        enabled: () => '已启用',
        disabled: () => '已禁用',
        providers_list: () => '服务商列表',
        add_provider: () => '添加 Provider',
        no_providers: () => '尚未配置任何 AI Provider',
        no_providers_desc: () => '请添加一个 OpenAI 兼容服务',
        form_create_title: () => '添加新 AI Provider',
        form_edit_title: () => '编辑 AI Provider',
        quick_fill_presets: () => '快速填充预设:',
        cancel: () => '取消',
        save: () => '保存配置',
        name_label: () => 'Provider 显示名称',
        base_url_label: () => 'API Base URL',
        api_key_label: () => 'API Key',
        model_label: () => '模型名称',
        show: () => '显示',
        hide: () => '隐藏',
        fetch_models: () => '获取模型列表',
        test_connection: () => '测试连接',
        custom_system_prompt_label: () => '自定义全局 System Prompt',
        custom_system_prompt_placeholder: () => '输入附加的系统指令...',
        custom_system_prompt_tip: () => '提示词说明',
        trust_mode_label: () => '高风险操作完全信任模式',
        trust_mode_desc: () => '完全信任说明',
        max_iterations_label: () => '单次最大执行轮次 (Max Iterations)',
        max_iterations_desc: () => '限制 AI 单次任务内思考与调用工具的最大循环次数',
        max_iterations_unit: () => '轮',
      },
    },
    plugins: {
      settings_title: () => '插件设置',
      source_default: () => '管理插件',
      source_env: () => '环境变量指定',
      source_config: () => '配置指定',
      reload_success: () => '插件已重载',
      reload_failed: () => '插件重载失败',
    },
    panels: {
      close: () => '关闭',
    },
    common: {
      label_browser_storage: () => '浏览器存储',
    },
  }),
}));

// Mock platform
vi.mock('@/lib/platform', () => ({
  isTauriEnv: () => true,
}));

// Mock sonner toast
vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  },
}));

describe('PathSettingItem', () => {
  it('正确渲染路径、标签与操作按钮', () => {
    const handleSelect = vi.fn();
    const handleOpen = vi.fn();

    render(
      <PathSettingItem
        label="测试目录"
        description="测试目录描述"
        path="/data/test-dir"
        icon={Folder}
        onSelectDirectory={handleSelect}
        onOpenDirectory={handleOpen}
      />
    );

    expect(screen.getByText('测试目录')).toBeInTheDocument();
    expect(screen.getByText('测试目录描述')).toBeInTheDocument();
    expect(screen.getByText('/data/test-dir')).toBeInTheDocument();

    const selectBtn = screen.getByTitle('选择目录');
    fireEvent.click(selectBtn);
    expect(handleSelect).toHaveBeenCalled();

    const openBtn = screen.getByTitle('打开目录');
    fireEvent.click(openBtn);
    expect(handleOpen).toHaveBeenCalled();
  });
  it('支持渲染徽标与扩展操作按钮', () => {
    render(
      <PathSettingItem
        label="插件目录"
        description="插件路径"
        path="/data/plugins"
        icon={Folder}
        badge={<span data-testid="test-badge">自定义徽标</span>}
        extraHeaderAction={<button type="button">管理</button>}
      />
    );

    expect(screen.getByTestId('test-badge')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '管理' })).toBeInTheDocument();
  });

  it('文件模式下渲染打开文件与打开所在目录按钮', () => {
    const handleOpenFile = vi.fn();
    const handleOpenFolder = vi.fn();

    render(
      <PathSettingItem
        label="配置文件"
        description="系统配置"
        path="/path/to/settings.bin"
        icon={Folder}
        isFile
        onOpenFile={handleOpenFile}
        onOpenDirectory={handleOpenFolder}
      />
    );

    const openFileBtn = screen.getByTitle('打开文件');
    fireEvent.click(openFileBtn);
    expect(handleOpenFile).toHaveBeenCalled();

    const openFolderBtn = screen.getByTitle('打开所在目录');
    fireEvent.click(openFolderBtn);
    expect(handleOpenFolder).toHaveBeenCalled();
  });
});

describe('SettingsDialog', () => {
  beforeEach(() => {
    useUIStore.setState({
      showSettingsDialog: true,
      settingsDialogTab: 'general',
    });
    useSettingsStore.setState({
      theme: 'dark',
      locale: 'zh-CN',
      defaultExecutionTimeoutMs: 30000,
      pluginMaxConcurrency: 256,
      pluginQueueCapacity: 2048,
      flowsDir: '/test/flows',
      reportDir: '/test/reports',
      logDir: '/test/logs',
    });
  });

  it('对话框打开时渲染标题和分类导航项', () => {
    render(<SettingsDialog />);

    expect(screen.getByText('全局设置')).toBeInTheDocument();
    expect(screen.getAllByText('常规与外观').length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText('存储与路径').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('AI 助手模型')).toBeInTheDocument();
    expect(screen.getByText('引擎与性能')).toBeInTheDocument();
  });

  it('切换到存储 Tab 时展示存储与路径配置项', () => {
    render(<SettingsDialog />);

    const storageTabBtn = screen.getAllByText('存储与路径')[0];
    fireEvent.click(storageTabBtn);

    expect(screen.getByText('流程保存目录')).toBeInTheDocument();
    expect(screen.getByText('插件存储目录')).toBeInTheDocument();
    expect(screen.getByText('报告目录')).toBeInTheDocument();
    expect(screen.getByText('日志目录')).toBeInTheDocument();
  });

  it('切换到引擎 Tab 时展示超时与并发配置', () => {
    render(<SettingsDialog />);

    const engineTabBtn = screen.getByText('引擎与性能');
    fireEvent.click(engineTabBtn);

    expect(screen.getByText('节点默认执行超时')).toBeInTheDocument();
    expect(screen.getByText('插件最大并发数')).toBeInTheDocument();
    expect(screen.getByText('插件通信队列容量')).toBeInTheDocument();
    expect(screen.getByText('10s')).toBeInTheDocument();
    expect(screen.getByText('256 (推荐)')).toBeInTheDocument();
    expect(screen.getByText('2048 (推荐)')).toBeInTheDocument();
  });

  it('切换到网络 Tab 时展示 Ingress 网关端口配置与预览', () => {
    render(<SettingsDialog />);

    const networkTabBtn = screen.getByText('网络与网关');
    fireEvent.click(networkTabBtn);

    expect(screen.getByText('全局 Ingress 默认网关端口')).toBeInTheDocument();
    expect(screen.getByText('网关访问路由地址预览')).toBeInTheDocument();
    expect(screen.getByText('共享网关模式')).toBeInTheDocument();
    expect(screen.getByText('专属独立端口模式')).toBeInTheDocument();
  });

  it('切换到 AI Tab 时展示 AI Provider 配置，点击添加 Provider 后展示快速填充预设与正确样式的保存按钮', () => {
    render(<SettingsDialog />);

    const aiTabBtn = screen.getByText('AI 助手模型');
    fireEvent.click(aiTabBtn);

    expect(screen.getByText('AI Provider 配置')).toBeInTheDocument();
    expect(screen.getByText('服务商列表')).toBeInTheDocument();

    const addBtn = screen.getByText('添加 Provider');
    fireEvent.click(addBtn);

    // 验证快速填充预设多语言文案显示
    expect(screen.getByText('快速填充预设:')).toBeInTheDocument();

    // 验证保存按钮存在且包含 hover:bg-primary/90 防止变白
    const saveBtn = screen.getByText('保存配置');
    expect(saveBtn).toBeInTheDocument();
    expect(saveBtn.className).toContain('bg-primary');
    expect(saveBtn.className).toContain('hover:bg-primary/90');
  });

  it('在引擎 Tab 中点击打开插件管理应关闭全局设置弹窗并打开插件弹窗（消除弹窗叠弹窗）', () => {
    render(<SettingsDialog />);

    const engineTabBtn = screen.getByText('引擎与性能');
    fireEvent.click(engineTabBtn);

    const openPluginsBtn = screen.getByRole('button', { name: /打开插件管理/ });
    fireEvent.click(openPluginsBtn);

    expect(useUIStore.getState().showSettingsDialog).toBe(false);
    expect(useUIStore.getState().showPluginSettingsDialog).toBe(true);
  });

  it('在存储 Tab 中点击打开插件管理应关闭全局设置弹窗并打开插件弹窗（消除弹窗叠弹窗）', () => {
    useUIStore.setState({
      showSettingsDialog: true,
      showPluginSettingsDialog: false,
    });
    render(<SettingsDialog />);

    const storageTabBtn = screen.getAllByText('存储与路径')[0];
    fireEvent.click(storageTabBtn);

    const openPluginsBtn = screen.getByRole('button', { name: /打开插件管理/ });
    fireEvent.click(openPluginsBtn);

    expect(useUIStore.getState().showSettingsDialog).toBe(false);
    expect(useUIStore.getState().showPluginSettingsDialog).toBe(true);
  });

  it('在常规 Tab 中点击重新体验引导应关闭设置并重置 welcomeStep 为 1', async () => {
    vi.useFakeTimers();
    localStorage.setItem('mpe-welcome-shown', 'true');

    render(<SettingsDialog />);

    const resetBtn = screen.getByRole('button', { name: /重新体验引导/ });
    fireEvent.click(resetBtn);

    expect(localStorage.getItem('mpe-welcome-shown')).toBeNull();
    expect(useUIStore.getState().showSettingsDialog).toBe(false);

    vi.advanceTimersByTime(200);
    expect(useUIStore.getState().welcomeStep).toBe(1);
    vi.useRealTimers();
  });

  it('在存储 Tab 中展示本地缓存管理，点击清空缓存能安全清理', () => {
    localStorage.setItem('temp-cache-key', 'foo');
    localStorage.setItem('locale', 'zh-CN');

    render(<SettingsDialog />);

    const storageTabBtn = screen.getAllByText('存储与路径')[0];
    fireEvent.click(storageTabBtn);

    const clearBtn = screen.getByRole('button', { name: /清空缓存/ });
    fireEvent.click(clearBtn);

    expect(localStorage.getItem('temp-cache-key')).toBeNull();
    expect(localStorage.getItem('locale')).toBe('zh-CN');
  });
});
