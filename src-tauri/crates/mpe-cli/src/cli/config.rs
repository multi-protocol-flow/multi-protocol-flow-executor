//! CLI config module — multi-level configuration loading
//!
//! Configuration priority (highest to lowest):
//! 1. Environment variables (`MPE_FLOWS_DIR`, `MPE_REPORTS_DIR`, `MPE_ENVIRONMENTS_DIR`)
//! 2. Selected workspace (`MPE_WORKSPACE` id/name, otherwise the active workspace in
//!    `<data_dir>/workspaces.json`; override the registry path with `MPE_WORKSPACE_REGISTRY`)
//! 3. Config file (`<data_dir>/config.toml` or `$MPE_CONFIG`)
//! 4. Engine defaults (`flow_engine::storage::get_flows_dir()` etc.)
//!
//! `environments_dir` 的默认值与 GUI 保持一致：`<flows_dir>/environments`。
//! 这样 `MPE_FLOWS_DIR=/srv/flows` 时环境文件也在 `/srv/flows/environments`，
//! 而不是落回用户数据目录，避免同一套配置在 CLI 与 GUI 下读到不同的环境。
//!
//! Config file format:
//! ```toml
//! [storage]
//! flows_dir = "/path/to/flows"
//! reports_dir = "/path/to/reports"
//! environments_dir = "/path/to/environments"
//! ```

use std::path::PathBuf;

use serde::Deserialize;

// ── Config file structure ──────────────────────────────────────────────

/// Top-level config file structure
#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    /// Storage-related configuration
    #[serde(default)]
    storage: StorageConfig,
    /// Plugin-related configuration
    #[serde(default)]
    plugins: PluginConfig,
    /// Server-related configuration
    #[serde(default)]
    server: ServerConfig,
    /// AI provider configuration
    #[serde(default)]
    ai: AiFileConfig,
}

/// AI provider configuration from `[ai]` in config.toml
#[derive(Debug, Default, Deserialize)]
struct AiFileConfig {
    /// Optional base URL
    #[serde(default)]
    base_url: Option<String>,
    /// Optional API key
    #[serde(default)]
    api_key: Option<String>,
    /// Optional model name
    #[serde(default)]
    model: Option<String>,
    /// Optional sampling temperature
    #[serde(default)]
    temperature: Option<f32>,
    /// Optional max output tokens
    #[serde(default)]
    max_tokens: Option<u32>,
    /// Optional max agent iterations
    #[serde(default)]
    max_iterations: Option<u32>,
}

/// Resolved AI config for CLI / headless `mpe ai`
#[derive(Debug, Clone, Default)]
pub struct AiCliConfig {
    /// Base URL (env `MPE_AI_BASE_URL` > config file)
    pub base_url: Option<String>,
    /// API key (env `MPE_AI_API_KEY` > config file)
    pub api_key: Option<String>,
    /// Model name (env `MPE_AI_MODEL` > config file)
    pub model: Option<String>,
    /// Sampling temperature (env `MPE_AI_TEMPERATURE` > config file)
    pub temperature: Option<f32>,
    /// Max output tokens (env `MPE_AI_MAX_TOKENS` > config file)
    pub max_tokens: Option<u32>,
    /// Max agent iterations (env `MPE_AI_MAX_ITERATIONS` > config file)
    pub max_iterations: Option<u32>,
}

/// Plugin configuration from config file
#[derive(Debug, Default, Deserialize)]
struct PluginConfig {
    /// Max concurrent requests per plugin process
    #[serde(default)]
    max_concurrency: Option<usize>,
    /// Queue capacity
    #[serde(default)]
    queue_capacity: Option<usize>,
}

/// Server configuration from config file
#[derive(Debug, Default, Deserialize)]
struct ServerConfig {
    /// Default Ingress gateway port
    #[serde(default)]
    port: Option<u16>,
}

/// Storage configuration from config file
///
/// All fields are optional, fall back to env vars or engine defaults when missing.
#[derive(Debug, Default, Deserialize)]
struct StorageConfig {
    /// Flow file storage directory
    #[serde(default)]
    flows_dir: Option<PathBuf>,
    /// Report storage directory
    #[serde(default)]
    reports_dir: Option<PathBuf>,
    /// Plugin directory
    #[serde(default)]
    plugins_dir: Option<PathBuf>,
    /// Environments directory
    #[serde(default)]
    environments_dir: Option<PathBuf>,
}

// ── Resolved config ────────────────────────────────────────────────────

/// CLI application config (all paths resolved, no Option)
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Flow file storage directory
    pub flows_dir: PathBuf,
    /// Report storage directory
    pub reports_dir: PathBuf,
    /// Plugin directory
    pub plugins_dir: PathBuf,
    /// Environments storage directory
    pub environments_dir: PathBuf,
    /// Plugin connection configuration
    #[cfg(feature = "plugin-manager")]
    pub plugin_connection_config: flow_engine::ConnectionConfig,
    /// Default Ingress gateway port
    pub ingress_port: u16,
    /// AI provider configuration
    pub ai: AiCliConfig,
}

impl AppConfig {
    /// Load config from multi-level sources
    ///
    /// Resolution priority: env vars > config file > engine defaults.
    /// No error if config file doesn't exist, silently use defaults.
    ///
    /// # Errors
    /// Returns error only when engine default paths cannot be determined (e.g., HOME env var missing).
    pub fn load() -> Result<AppConfig, String> {
        // 1. Try loading config file
        let config_file = Self::load_config_file()?;

        // 2. Workspace selection: MPE_WORKSPACE > registry active workspace
        let workspace = Self::select_workspace()?;

        // 3. Resolve field by field: env vars > workspace > config file > engine defaults
        let workspace_flows = workspace
            .as_ref()
            .map(|w| PathBuf::from(&w.flows_dir));
        let flows_dir = Self::resolve_path(
            "MPE_FLOWS_DIR",
            workspace_flows.or_else(|| {
                config_file
                    .as_ref()
                    .and_then(|c| c.storage.flows_dir.clone())
            }),
            &flow_engine::storage::get_flows_dir,
        )?;

        let reports_dir = Self::resolve_path(
            "MPE_REPORTS_DIR",
            workspace
                .as_ref()
                .map(|w| PathBuf::from(&w.reports_dir))
                .or_else(|| {
                    config_file
                        .as_ref()
                        .and_then(|c| c.storage.reports_dir.clone())
                }),
            &flow_engine::storage::get_reports_dir,
        )?;

        // 默认随已解析的 flows_dir 走（<flows_dir>/environments），与 GUI 派发规则一致
        let workspace_environments = workspace
            .as_ref()
            .map(|w| PathBuf::from(&w.environments_dir));
        let environments_dir = Self::resolve_path(
            "MPE_ENVIRONMENTS_DIR",
            workspace_environments.or_else(|| {
                config_file
                    .as_ref()
                    .and_then(|c| c.storage.environments_dir.clone())
            }),
            &|| Ok(flows_dir.join("environments")),
        )?;

        // Plugins: env > config file > data dir/plugins > ./plugins fallback
        let plugins_dir = Self::resolve_path(
            "MPE_PLUGIN_DIR",
            config_file
                .as_ref()
                .and_then(|c| c.storage.plugins_dir.clone()),
            &|| {
                flow_engine::storage::get_data_dir()
                    .map(|d| d.join("plugins"))
                    .or_else(|_| Ok(PathBuf::from("plugins")))
            },
        )?;
        #[cfg(feature = "plugin-manager")]
        let mut plugin_connection_config = flow_engine::ConnectionConfig::default();
        #[cfg(feature = "plugin-manager")]
        if let Some(concurrency) = std::env::var("MPE_PLUGIN_MAX_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&c| c > 0)
            .or_else(|| {
                config_file
                    .as_ref()
                    .and_then(|c| c.plugins.max_concurrency)
                    .filter(|&c| c > 0)
            })
        {
            plugin_connection_config.max_concurrent_requests = concurrency;
        }
        #[cfg(feature = "plugin-manager")]
        if let Some(queue_cap) = std::env::var("MPE_PLUGIN_QUEUE_CAPACITY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&q| q > 0)
            .or_else(|| {
                config_file
                    .as_ref()
                    .and_then(|c| c.plugins.queue_capacity)
                    .filter(|&q| q > 0)
            })
        {
            plugin_connection_config.queue_capacity = queue_cap;
        }

        let ingress_port = std::env::var("MPE_INGRESS_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|&p| p > 0)
            .or_else(|| {
                config_file
                    .as_ref()
                    .and_then(|c| c.server.port)
                    .filter(|&p| p > 0)
            })
            .unwrap_or(flow_engine::ingress::DEFAULT_GATEWAY_PORT);

        let ai_file = config_file
            .as_ref()
            .map(|c| AiFileConfig {
                base_url: c.ai.base_url.clone(),
                api_key: c.ai.api_key.clone(),
                model: c.ai.model.clone(),
                temperature: c.ai.temperature,
                max_tokens: c.ai.max_tokens,
                max_iterations: c.ai.max_iterations,
            })
            .unwrap_or_default();
        let env_string = |name: &str| -> Option<String> {
            std::env::var(name).ok().filter(|v| !v.trim().is_empty())
        };
        let env_f32 = |name: &str| -> Result<Option<f32>, String> {
            match std::env::var(name) {
                Ok(v) if !v.trim().is_empty() => v
                    .trim()
                    .parse::<f32>()
                    .map(Some)
                    .map_err(|e| format!("invalid {} value: {}", name, e)),
                _ => Ok(None),
            }
        };
        let env_u32 = |name: &str| -> Result<Option<u32>, String> {
            match std::env::var(name) {
                Ok(v) if !v.trim().is_empty() => v
                    .trim()
                    .parse::<u32>()
                    .map(Some)
                    .map_err(|e| format!("invalid {} value: {}", name, e)),
                _ => Ok(None),
            }
        };
        let ai = AiCliConfig {
            base_url: env_string("MPE_AI_BASE_URL").or(ai_file.base_url),
            api_key: env_string("MPE_AI_API_KEY").or(ai_file.api_key),
            model: env_string("MPE_AI_MODEL").or(ai_file.model),
            temperature: env_f32("MPE_AI_TEMPERATURE")?.or(ai_file.temperature),
            max_tokens: env_u32("MPE_AI_MAX_TOKENS")?.or(ai_file.max_tokens),
            max_iterations: env_u32("MPE_AI_MAX_ITERATIONS")?.or(ai_file.max_iterations),
        };

        Ok(AppConfig {
            flows_dir,
            reports_dir,
            plugins_dir,
            environments_dir,
            #[cfg(feature = "plugin-manager")]
            plugin_connection_config,
            ingress_port,
            ai,
        })
    }

    /// 解析选中的工作区：`MPE_WORKSPACE`（ID 或名称）优先，否则注册表的激活工作区
    fn select_workspace() -> Result<Option<flow_engine::workspace_registry::Workspace>, String> {
        let selected = std::env::var("MPE_WORKSPACE")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let registry = flow_engine::workspace_registry::load_registry()?;
        match (selected, registry) {
            (Some(key), Some(reg)) => {
                let ws = flow_engine::workspace_registry::find_workspace(&reg, &key)?;
                Ok(Some(ws.clone()))
            }
            (Some(key), None) => Err(format!(
                "workspace '{key}' not found: no workspace registry"
            )),
            (None, Some(reg)) => Ok(Some(
                flow_engine::workspace_registry::active_workspace_from(&reg),
            )),
            (None, None) => Ok(None),
        }
    }

    /// Try to load and parse config file
    ///
    /// Config file path: `$MPE_CONFIG` env var, or `<data_dir>/config.toml`
    /// Returns `Ok(None)` when file doesn't exist, no error.
    fn load_config_file() -> Result<Option<ConfigFile>, String> {
        let config_path = match std::env::var("MPE_CONFIG") {
            Ok(p) => PathBuf::from(p),
            Err(_) => flow_engine::storage::get_data_dir()?.join("config.toml"),
        };

        // Silently return None when config file doesn't exist
        if !config_path.try_exists().map_err(|e| {
            format!(
                "failed to check config file ({}): {}",
                config_path.display(),
                e
            )
        })? {
            return Ok(None);
        }

        let content = std::fs::read_to_string(&config_path).map_err(|e| {
            format!(
                "failed to read config file ({}): {}",
                config_path.display(),
                e
            )
        })?;

        let config: ConfigFile = toml::from_str(&content).map_err(|e| {
            format!(
                "failed to parse config file ({}): {}",
                config_path.display(),
                e
            )
        })?;

        Ok(Some(config))
    }

    /// Resolve a single path field by priority
    ///
    /// Priority: env var > config file value > engine default
    fn resolve_path(
        env_var: &str,
        file_value: Option<PathBuf>,
        default_fn: &dyn Fn() -> Result<PathBuf, String>,
    ) -> Result<PathBuf, String> {
        // Highest priority: env var
        if let Ok(val) = std::env::var(env_var) {
            let path = PathBuf::from(val);
            if path.is_absolute() {
                return Ok(path);
            }
            return Err(format!(
                "value of env var {} is not an absolute path: {}",
                env_var,
                path.display()
            ));
        }

        // Second priority: config file
        if let Some(path) = file_value {
            if path.is_absolute() {
                return Ok(path);
            }
            return Err(format!(
                "path in config file is not absolute: {}",
                path.display()
            ));
        }

        // Lowest priority: engine default
        default_fn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{LazyLock, Mutex};

    /// Global mutex to serialize all env-var-related tests, avoid parallel race
    static ENV_TEST_MUTEX: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    /// 隔离工作区注册表与 MPE_WORKSPACE，避免测试读取用户真实注册表
    struct WorkspaceTestEnv {
        _temp: tempfile::TempDir,
    }

    impl WorkspaceTestEnv {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
            std::env::remove_var("MPE_WORKSPACE");
            std::env::set_var("MPE_WORKSPACE_REGISTRY", temp.path().join("workspaces.json"));
            Self { _temp: temp }
        }
    }

    impl Drop for WorkspaceTestEnv {
        fn drop(&mut self) {
            std::env::remove_var("MPE_WORKSPACE_REGISTRY");
            std::env::remove_var("MPE_WORKSPACE");
        }
    }

    #[test]
    fn test_load_config_returns_defaults_when_no_file() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();
        // Clear any existing env vars for test isolation
        std::env::remove_var("MPE_CONFIG");
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");

        // Should successfully load defaults without config file
        let config = AppConfig::load();
        assert!(
            config.is_ok(),
            "should use defaults when no config file, no error expected"
        );

        let config = config.unwrap_or_else(|e| panic!("confirmed is_ok, should not fail: {e}"));
        assert!(config.flows_dir.to_string_lossy().contains("flows"));
        assert!(config.reports_dir.to_string_lossy().contains("reports"));
        assert!(config.plugins_dir.to_string_lossy().contains("plugins"));
    }

    #[test]
    fn test_env_var_overrides_default() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();

        // Clear all related env vars for test isolation
        std::env::remove_var("MPE_CONFIG");
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");

        let temp = std::env::temp_dir();

        std::env::set_var("MPE_FLOWS_DIR", temp.to_string_lossy().as_ref());
        std::env::set_var("MPE_REPORTS_DIR", temp.to_string_lossy().as_ref());

        let config = AppConfig::load().unwrap_or_else(|e| panic!("should load successfully: {e}"));

        assert_eq!(config.flows_dir, temp);
        assert_eq!(config.reports_dir, temp);
        // 环境目录默认跟随 flows_dir（与 GUI 一致），不落回用户数据目录
        assert_eq!(config.environments_dir, temp.join("environments"));

        // Cleanup
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");
    }

    #[test]
    fn test_environments_dir_env_var_overrides_flows_derivation() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();

        std::env::remove_var("MPE_CONFIG");
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");

        let temp = std::env::temp_dir();
        let env_dir = temp.join("mpe_env_override_probe");
        std::env::set_var("MPE_FLOWS_DIR", temp.to_string_lossy().as_ref());
        std::env::set_var("MPE_ENVIRONMENTS_DIR", env_dir.to_string_lossy().as_ref());

        let config = AppConfig::load().unwrap_or_else(|e| panic!("should load successfully: {e}"));
        assert_eq!(config.environments_dir, env_dir);

        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_ENVIRONMENTS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
    }

    #[test]
    fn test_relative_path_in_env_var_fails() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();

        // Clear all related env vars to avoid parallel test race
        std::env::remove_var("MPE_CONFIG");
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");

        std::env::set_var("MPE_FLOWS_DIR", "relative/path");

        let result = AppConfig::load();
        assert!(result.is_err());
        assert!(result
            .err()
            .unwrap_or_else(|| panic!("expected Err, got Ok"))
            .contains("absolute path"));

        std::env::remove_var("MPE_FLOWS_DIR");

        // MPE_PLUGIN_DIR relative path fails the same way
        std::env::set_var("MPE_PLUGIN_DIR", "relative/path");
        let result = AppConfig::load();
        assert!(result.is_err());
        assert!(result
            .err()
            .unwrap_or_else(|| panic!("expected Err, got Ok"))
            .contains("absolute path"));
        std::env::remove_var("MPE_PLUGIN_DIR");
    }

    #[test]
    fn test_config_file_with_storage_section() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();

        let temp_dir =
            tempfile::tempdir().unwrap_or_else(|e| panic!("failed to create temp dir: {e}"));
        let config_path = temp_dir.path().join("config.toml");

        let flows = temp_dir.path().join("my_flows");
        let reports = temp_dir.path().join("my_reports");
        let plugins = temp_dir.path().join("my_plugins");

        // Create directories to use absolute paths
        std::fs::create_dir_all(&flows).unwrap_or_else(|e| panic!("failed to create dir: {e}"));
        std::fs::create_dir_all(&reports).unwrap_or_else(|e| panic!("failed to create dir: {e}"));
        std::fs::create_dir_all(&plugins).unwrap_or_else(|e| panic!("failed to create dir: {e}"));

        let toml_content = format!(
            "[storage]\nflows_dir = \"{}\"\nreports_dir = \"{}\"\nplugins_dir = \"{}\"\n",
            flows.to_string_lossy().replace('\\', "\\\\"),
            reports.to_string_lossy().replace('\\', "\\\\"),
            plugins.to_string_lossy().replace('\\', "\\\\")
        );
        std::fs::write(&config_path, toml_content)
            .unwrap_or_else(|e| panic!("failed to write config file: {e}"));

        // Clear env vars, use config file
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_PLUGIN_DIR");
        std::env::set_var("MPE_CONFIG", config_path.to_string_lossy().as_ref());

        let config = AppConfig::load()
            .unwrap_or_else(|e| panic!("should load config file successfully: {e}"));
        assert_eq!(config.flows_dir, flows);
        assert_eq!(config.reports_dir, reports);
        assert_eq!(config.plugins_dir, plugins);

        // Cleanup
        std::env::remove_var("MPE_CONFIG");
    }

    #[test]
    fn test_workspace_overrides_config_file() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();
        std::env::remove_var("MPE_FLOWS_DIR");
        std::env::remove_var("MPE_REPORTS_DIR");
        std::env::remove_var("MPE_ENVIRONMENTS_DIR");

        let temp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let ws_flows = temp.path().join("ws_flows");
        let ws_reports = temp.path().join("ws_reports");
        let workspace = flow_engine::workspace_registry::create_workspace(
            "Project A",
            &ws_flows.to_string_lossy(),
            None,
            Some(&ws_reports.to_string_lossy()),
        )
        .unwrap_or_else(|e| panic!("{e}"));

        let config_path = temp.path().join("config.toml");
        std::fs::write(
            &config_path,
            format!(
                "[storage]\nflows_dir = \"{}\"\nreports_dir = \"{}\"\n",
                temp.path().join("cfg_flows").to_string_lossy(),
                temp.path().join("cfg_reports").to_string_lossy()
            ),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::env::set_var("MPE_CONFIG", &config_path);

        let config = AppConfig::load().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.flows_dir, ws_flows);
        assert_eq!(config.reports_dir, ws_reports);
        assert_eq!(config.environments_dir, ws_flows.join("environments"));

        std::env::remove_var("MPE_CONFIG");
        // 工作区按名称选择
        std::env::set_var("MPE_WORKSPACE", "Project A");
        let config = AppConfig::load().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.flows_dir, ws_flows);
        std::env::set_var("MPE_WORKSPACE", &workspace.id);
        let config = AppConfig::load().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.flows_dir, ws_flows);
        std::env::remove_var("MPE_WORKSPACE");
    }

    #[test]
    fn test_env_var_beats_workspace() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();
        std::env::remove_var("MPE_CONFIG");

        let temp = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let ws_flows = temp.path().join("ws_flows");
        let env_flows = temp.path().join("env_flows");
        flow_engine::workspace_registry::create_workspace(
            "Project B",
            &ws_flows.to_string_lossy(),
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        std::env::set_var("MPE_FLOWS_DIR", &env_flows);

        let config = AppConfig::load().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(config.flows_dir, env_flows);
        std::env::remove_var("MPE_FLOWS_DIR");
    }

    #[test]
    fn test_missing_mpe_workspace_without_registry_errors() {
        let _lock = ENV_TEST_MUTEX.lock().unwrap_or_else(|e| panic!("{e}"));
        let _ws_env = WorkspaceTestEnv::new();
        std::env::remove_var("MPE_CONFIG");
        std::env::set_var("MPE_WORKSPACE", "does-not-exist");

        let err = AppConfig::load()
            .err()
            .unwrap_or_else(|| panic!("expected Err"));
        assert!(err.contains("workspace 'does-not-exist' not found"), "{err}");
        std::env::remove_var("MPE_WORKSPACE");
    }
}
