//! 工作区注册表
//!
//! 工作区是一组按项目隔离的目录配置（流程 / 环境 / 报告）。注册表是宿主与 CLI 共享的
//! 单一 JSON 文件（`<data_dir>/workspaces.json`，可用 `MPE_WORKSPACE_REGISTRY` 覆盖），
//! GUI 和 `mpe-cli` 通过它解析同一套路径。日志目录、插件、AI 等应用级配置不在此范围。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage::get_data_dir;

/// 默认工作区 ID（首次启动由旧设置迁移生成）
pub const DEFAULT_WORKSPACE_ID: &str = "default";
/// 当前注册表 schema 版本
pub const REGISTRY_VERSION: u32 = 1;

/// 单个工作区的路径配置
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// 工作区唯一 ID（UUID 或 `default`）
    pub id: String,
    /// 展示名称（唯一，不区分 ASCII 大小写）
    pub name: String,
    /// 流程文件目录
    pub flows_dir: String,
    /// 环境文件目录（始终为绝对路径；空值在写入时派生为 `<flows_dir>/environments`）
    pub environments_dir: String,
    /// 报告存储目录
    pub reports_dir: String,
}

/// 工作区注册表文件内容
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRegistry {
    /// schema 版本
    pub version: u32,
    /// 当前激活工作区 ID
    pub active_workspace_id: String,
    /// 全部工作区
    pub workspaces: Vec<Workspace>,
}

/// 首次生成默认工作区的路径种子（由宿主从旧设置 / CLI 旧配置解析得到）
#[derive(Clone, Debug)]
pub struct WorkspaceSeed {
    /// 流程目录
    pub flows_dir: String,
    /// 环境目录
    pub environments_dir: String,
    /// 报告目录
    pub reports_dir: String,
}

/// 注册表文件路径：`MPE_WORKSPACE_REGISTRY` 优先，否则 `<data_dir>/workspaces.json`
pub fn registry_path() -> Result<PathBuf, String> {
    if let Ok(path) = std::env::var("MPE_WORKSPACE_REGISTRY") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    Ok(get_data_dir()?.join("workspaces.json"))
}

/// 读取注册表
///
/// 文件不存在返回 `Ok(None)`；解析失败、版本不支持或没有工作区返回 `Err`。
/// 若 `active_workspace_id` 不在列表中，返回值的 active 会规范化为第一个工作区。
pub fn load_registry() -> Result<Option<WorkspaceRegistry>, String> {
    let path = registry_path()?;
    if !path
        .try_exists()
        .map_err(|e| format!("failed to check workspace registry {}: {e}", path.display()))?
    {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read workspace registry {}: {e}", path.display()))?;
    let mut registry: WorkspaceRegistry = serde_json::from_str(&content)
        .map_err(|e| format!("invalid workspace registry at {}: {e}", path.display()))?;
    if registry.version != REGISTRY_VERSION {
        return Err(format!(
            "unsupported workspace registry version {} at {}",
            registry.version,
            path.display()
        ));
    }
    if registry.workspaces.is_empty() {
        return Err(format!(
            "workspace registry at {} has no workspaces",
            path.display()
        ));
    }
    if !registry
        .workspaces
        .iter()
        .any(|w| w.id == registry.active_workspace_id)
    {
        registry.active_workspace_id = registry.workspaces[0].id.clone();
    }
    Ok(Some(registry))
}

/// 原子写入注册表（同目录临时文件 + persist）
pub fn save_registry(registry: &WorkspaceRegistry) -> Result<(), String> {
    let path = registry_path()?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent).map_err(|e| {
        format!(
            "failed to create workspace registry directory {}: {e}",
            parent.display()
        )
    })?;
    let json = serde_json::to_string_pretty(registry)
        .map_err(|e| format!("failed to serialize workspace registry: {e}"))?;
    let mut temp_file = tempfile::NamedTempFile::new_in(&parent).map_err(|e| {
        format!(
            "failed to create temp workspace registry in {}: {e}",
            parent.display()
        )
    })?;
    std::io::Write::write_all(&mut temp_file, json.as_bytes())
        .and_then(|_| temp_file.as_file().sync_all())
        .map_err(|e| format!("failed to write workspace registry {}: {e}", path.display()))?;
    temp_file
        .persist(&path)
        .map_err(|e| format!("failed to persist workspace registry {}: {e}", path.display()))?;
    Ok(())
}

fn derived_environments_dir(flows_dir: &str) -> String {
    PathBuf::from(flows_dir)
        .join("environments")
        .to_string_lossy()
        .to_string()
}

fn create_workspace_dirs(workspace: &Workspace) -> Result<(), String> {
    for (label, dir) in [
        ("flows", &workspace.flows_dir),
        ("environments", &workspace.environments_dir),
        ("reports", &workspace.reports_dir),
    ] {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("failed to create workspace {label} directory {dir}: {e}"))?;
    }
    Ok(())
}

/// 首次启动迁移：注册表不存在时用 `seed` 生成 `default` 工作区并保存
pub fn ensure_registry(seed: &WorkspaceSeed) -> Result<WorkspaceRegistry, String> {
    if let Some(registry) = load_registry()? {
        // load_registry 已规范化 active id；落盘一次保证文件与实际一致
        save_registry(&registry)?;
        return Ok(registry);
    }
    let flows_dir = seed.flows_dir.trim().to_string();
    if flows_dir.is_empty() {
        return Err("flows directory cannot be empty".to_string());
    }
    let environments_dir = {
        let trimmed = seed.environments_dir.trim();
        if trimmed.is_empty() {
            derived_environments_dir(&flows_dir)
        } else {
            trimmed.to_string()
        }
    };
    let reports_dir = {
        let trimmed = seed.reports_dir.trim();
        if trimmed.is_empty() {
            workspace_data_dir(DEFAULT_WORKSPACE_ID)?
                .join("reports")
                .to_string_lossy()
                .to_string()
        } else {
            trimmed.to_string()
        }
    };
    let workspace = Workspace {
        id: DEFAULT_WORKSPACE_ID.to_string(),
        name: "Default".to_string(),
        flows_dir,
        environments_dir,
        reports_dir,
    };
    let registry = WorkspaceRegistry {
        version: REGISTRY_VERSION,
        active_workspace_id: workspace.id.clone(),
        workspaces: vec![workspace],
    };
    save_registry(&registry)?;
    Ok(registry)
}

/// 按 ID 或名称查找工作区（先精确匹配 ID，再匹配去除首尾空白的名称）
pub fn find_workspace<'a>(
    registry: &'a WorkspaceRegistry,
    key: &str,
) -> Result<&'a Workspace, String> {
    if let Some(ws) = registry.workspaces.iter().find(|w| w.id == key) {
        return Ok(ws);
    }
    let trimmed = key.trim();
    registry
        .workspaces
        .iter()
        .find(|w| w.name == trimmed)
        .ok_or_else(|| format!("workspace '{key}' not found"))
}

/// 从注册表取出当前激活工作区
pub fn active_workspace_from(registry: &WorkspaceRegistry) -> Workspace {
    registry
        .workspaces
        .iter()
        .find(|w| w.id == registry.active_workspace_id)
        .cloned()
        .unwrap_or_else(|| registry.workspaces[0].clone())
}

/// 读取当前激活工作区（注册表不存在时报错）
pub fn active_workspace() -> Result<Workspace, String> {
    let path = registry_path()?;
    let registry = load_registry()?.ok_or_else(|| {
        format!(
            "workspace registry not found at {}",
            path.display()
        )
    })?;
    Ok(active_workspace_from(&registry))
}

/// 工作区私有数据目录：`<data_dir>/workspaces/<id>`（数据源连接等本机私有文件）
pub fn workspace_data_dir(id: &str) -> Result<PathBuf, String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid workspace id '{id}'"));
    }
    Ok(get_data_dir()?.join("workspaces").join(id))
}

/// 新建工作区；注册表不存在时以新工作区为激活项创建注册表
pub fn create_workspace(
    name: &str,
    flows_dir: &str,
    environments_dir: Option<&str>,
    reports_dir: Option<&str>,
) -> Result<Workspace, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("workspace name cannot be empty".to_string());
    }
    let flows_dir = flows_dir.trim();
    if flows_dir.is_empty() {
        return Err("flows directory cannot be empty".to_string());
    }
    let mut registry = match load_registry()? {
        Some(reg) => {
            if reg
                .workspaces
                .iter()
                .any(|w| w.name.eq_ignore_ascii_case(name))
            {
                return Err(format!("workspace name '{name}' already exists"));
            }
            reg
        }
        None => WorkspaceRegistry {
            version: REGISTRY_VERSION,
            active_workspace_id: String::new(),
            workspaces: Vec::new(),
        },
    };
    let id = uuid::Uuid::new_v4().to_string();
    let environments_dir = match environments_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => dir.to_string(),
        None => derived_environments_dir(flows_dir),
    };
    let reports_dir = match reports_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => dir.to_string(),
        None => workspace_data_dir(&id)?
            .join("reports")
            .to_string_lossy()
            .to_string(),
    };
    let workspace = Workspace {
        id: id.clone(),
        name: name.to_string(),
        flows_dir: flows_dir.to_string(),
        environments_dir,
        reports_dir,
    };
    create_workspace_dirs(&workspace)?;
    let is_first = registry.workspaces.is_empty();
    registry.workspaces.push(workspace.clone());
    if is_first || registry.active_workspace_id.is_empty() {
        registry.active_workspace_id = id;
    }
    save_registry(&registry)?;
    Ok(workspace)
}

/// 更新工作区路径（不支持改名）；空环境目录派生为 `<flows_dir>/environments`，
/// 空报告目录保留原值
pub fn update_workspace_paths(
    id: &str,
    flows_dir: &str,
    environments_dir: &str,
    reports_dir: &str,
) -> Result<Workspace, String> {
    let mut registry = load_registry()?
        .ok_or_else(|| "workspace registry not found".to_string())?;
    let index = registry
        .workspaces
        .iter()
        .position(|w| w.id == id)
        .ok_or_else(|| format!("workspace '{id}' not found"))?;
    let flows = flows_dir.trim();
    if flows.is_empty() {
        return Err("flows directory cannot be empty".to_string());
    }
    let env_trimmed = environments_dir.trim();
    let environments = if env_trimmed.is_empty() {
        derived_environments_dir(flows)
    } else {
        env_trimmed.to_string()
    };
    let reports_trimmed = reports_dir.trim();
    let reports = if reports_trimmed.is_empty() {
        registry.workspaces[index].reports_dir.clone()
    } else {
        reports_trimmed.to_string()
    };
    let updated = Workspace {
        id: registry.workspaces[index].id.clone(),
        name: registry.workspaces[index].name.clone(),
        flows_dir: flows.to_string(),
        environments_dir: environments,
        reports_dir: reports,
    };
    create_workspace_dirs(&updated)?;
    registry.workspaces[index] = updated.clone();
    save_registry(&registry)?;
    Ok(updated)
}

/// 切换激活工作区（按 ID 或名称），返回切换后的工作区
pub fn switch_active_workspace(key: &str) -> Result<Workspace, String> {
    let mut registry = load_registry()?
        .ok_or_else(|| "workspace registry not found".to_string())?;
    let workspace = find_workspace(&registry, key)?.clone();
    create_workspace_dirs(&workspace)?;
    registry.active_workspace_id = workspace.id.clone();
    save_registry(&registry)?;
    Ok(workspace)
}

/// 删除工作区注册项（不删除磁盘文件）；禁止删除激活项或最后一个工作区
pub fn delete_workspace(key: &str) -> Result<(), String> {
    let mut registry = load_registry()?
        .ok_or_else(|| "workspace registry not found".to_string())?;
    let workspace = find_workspace(&registry, key)?.clone();
    if workspace.id == registry.active_workspace_id {
        return Err("cannot delete the active workspace".to_string());
    }
    if registry.workspaces.len() == 1 {
        return Err("cannot delete the last workspace".to_string());
    }
    registry.workspaces.retain(|w| w.id != workspace.id);
    save_registry(&registry)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct RegistryEnv {
        _guard: std::sync::MutexGuard<'static, ()>,
        temp: tempfile::TempDir,
        path: PathBuf,
    }

    impl RegistryEnv {
        fn new() -> Self {
            let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let temp = tempfile::TempDir::new().unwrap();
            let path = temp.path().join("workspaces.json");
            std::env::set_var("MPE_WORKSPACE_REGISTRY", &path);
            Self {
                _guard: guard,
                temp,
                path,
            }
        }
    }

    impl Drop for RegistryEnv {
        fn drop(&mut self) {
            std::env::remove_var("MPE_WORKSPACE_REGISTRY");
        }
    }

    fn seed(env: &RegistryEnv) -> WorkspaceSeed {
        let root = env.temp.path();
        WorkspaceSeed {
            flows_dir: root.join("flows").to_string_lossy().to_string(),
            environments_dir: String::new(),
            reports_dir: root.join("reports").to_string_lossy().to_string(),
        }
    }

    #[test]
    fn ensure_registry_creates_default_workspace() {
        let env = RegistryEnv::new();
        let reg = ensure_registry(&seed(&env)).unwrap();
        assert_eq!(reg.active_workspace_id, DEFAULT_WORKSPACE_ID);
        assert_eq!(reg.workspaces.len(), 1);
        let ws = &reg.workspaces[0];
        assert_eq!(ws.name, "Default");
        assert_eq!(
            ws.environments_dir,
            env.temp.path().join("flows").join("environments").to_string_lossy()
        );
        assert_eq!(env.path.exists(), true);
        assert_eq!(load_registry().unwrap(), Some(reg));
    }

    #[test]
    fn create_normalizes_and_rejects_duplicates() {
        let env = RegistryEnv::new();
        ensure_registry(&seed(&env)).unwrap();
        let flows = env.temp.path().join("a/flows");
        let created = create_workspace(
            "Project A",
            &format!("  {}  ", flows.to_string_lossy()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(created.flows_dir, flows.to_string_lossy());
        assert_eq!(
            created.environments_dir,
            flows.join("environments").to_string_lossy()
        );
        assert!(created.reports_dir.ends_with("reports"));
        assert!(Path::new(&created.flows_dir).exists());
        assert!(Path::new(&created.environments_dir).exists());
        assert!(Path::new(&created.reports_dir).exists());
        // active stays default
        assert_eq!(active_workspace().unwrap().id, DEFAULT_WORKSPACE_ID);
        let dup = create_workspace(
            "project a",
            &env.temp.path().join("dup").to_string_lossy(),
            None,
            None,
        );
        assert!(dup.unwrap_err().contains("already exists"));
    }

    #[test]
    fn create_without_registry_makes_new_workspace_active() {
        let env = RegistryEnv::new();
        let flows = env.temp.path().join("first-flows");
        let ws =
            create_workspace("first", &flows.to_string_lossy(), None, None).unwrap();
        assert_eq!(active_workspace().unwrap().id, ws.id);
    }

    #[test]
    fn update_derives_env_and_preserves_reports() {
        let env = RegistryEnv::new();
        ensure_registry(&seed(&env)).unwrap();
        let flows_b = env.temp.path().join("b-flows");
        let created =
            create_workspace("B", &flows_b.to_string_lossy(), None, None).unwrap();
        let flows_b2 = env.temp.path().join("b2-flows");
        let updated = update_workspace_paths(
            &created.id,
            &flows_b2.to_string_lossy(),
            "",
            "",
        )
        .unwrap();
        assert_eq!(updated.flows_dir, flows_b2.to_string_lossy());
        assert_eq!(
            updated.environments_dir,
            flows_b2.join("environments").to_string_lossy()
        );
        assert_eq!(updated.reports_dir, created.reports_dir);
    }

    #[test]
    fn switch_by_id_and_name_and_delete_rules() {
        let env = RegistryEnv::new();
        ensure_registry(&seed(&env)).unwrap();
        let flows_a = env.temp.path().join("alpha");
        let flows_b = env.temp.path().join("beta");
        let a = create_workspace("Alpha", &flows_a.to_string_lossy(), None, None).unwrap();
        let b = create_workspace("Beta", &flows_b.to_string_lossy(), None, None).unwrap();
        assert_eq!(switch_active_workspace("Alpha").unwrap().id, a.id);
        assert_eq!(active_workspace().unwrap().id, a.id);
        assert_eq!(switch_active_workspace(&b.id).unwrap().id, b.id);

        assert_eq!(
            delete_workspace(&b.id).unwrap_err(),
            "cannot delete the active workspace"
        );
        delete_workspace("Alpha").unwrap();
        let reg = load_registry().unwrap().unwrap();
        assert_eq!(reg.workspaces.len(), 2);
        assert!(flows_a.exists());

        // 删除非激活项后检查剩余项，再验证激活项拒绝删除
        switch_active_workspace(DEFAULT_WORKSPACE_ID).unwrap();
        delete_workspace("Beta").unwrap();
        assert_eq!(
            delete_workspace(DEFAULT_WORKSPACE_ID).unwrap_err(),
            "cannot delete the active workspace"
        );
        assert_eq!(load_registry().unwrap().unwrap().workspaces.len(), 1);
    }

    #[test]
    fn delete_active_workspace_rejected() {
        let env = RegistryEnv::new();
        let flows = env.temp.path().join("only-flows");
        let ws = create_workspace("only", &flows.to_string_lossy(), None, None).unwrap();
        assert_eq!(
            delete_workspace(&ws.id).unwrap_err(),
            "cannot delete the active workspace"
        );
    }

    #[test]
    fn invalid_workspace_id_rejected() {
        assert_eq!(
            workspace_data_dir("../escape").unwrap_err(),
            "invalid workspace id '../escape'"
        );
        assert!(workspace_data_dir("default").is_ok());
        assert!(workspace_data_dir("a-b_c123").is_ok());
    }

    #[test]
    fn corrupt_and_unsupported_registry_errors() {
        let env = RegistryEnv::new();
        std::fs::write(&env.path, "{not json").unwrap();
        assert!(load_registry().unwrap_err().contains("invalid workspace registry"));

        std::fs::write(
            &env.path,
            r#"{"version":99,"activeWorkspaceId":"default","workspaces":[]}"#,
        )
        .unwrap();
        assert!(load_registry()
            .unwrap_err()
            .contains("unsupported workspace registry version 99"));

        std::fs::write(
            &env.path,
            r#"{"version":1,"activeWorkspaceId":"default","workspaces":[]}"#,
        )
        .unwrap();
        assert!(load_registry()
            .unwrap_err()
            .contains("has no workspaces"));
    }

    #[test]
    fn invalid_active_id_normalized_to_first() {
        let env = RegistryEnv::new();
        let ws = create_workspace("w", "/tmp/mpe-w", None, None).unwrap();
        let mut reg = load_registry().unwrap().unwrap();
        reg.active_workspace_id = "missing".to_string();
        save_registry(&reg).unwrap();
        let loaded = load_registry().unwrap().unwrap();
        assert_eq!(loaded.active_workspace_id, ws.id);
        let ensured = ensure_registry(&seed(&env)).unwrap();
        assert_eq!(ensured.active_workspace_id, ws.id);
    }
}
