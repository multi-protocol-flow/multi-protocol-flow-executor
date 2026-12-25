//! 工作区 IPC 命令
//!
//! 管理按项目隔离的目录配置（流程 / 环境 / 报告）与激活工作区。
//! 当前激活工作区在 GUI 进程内缓存于 [`ActiveWorkspaceState`]，CLI 修改注册表
//! 不会影响运行中的 GUI；切换只在通过本模块命令并满足空闲条件后生效。

use std::sync::Arc;

use tauri::State;
use tokio::sync::Mutex;

use flow_engine::workspace_registry::{
    self, Workspace, WorkspaceRegistry,
};

use crate::tauri_commands::{
    DatasetExecutionSessionManager, DebugSessionManager, ExecutionSessionManager,
};

/// 当前激活工作区的进程内缓存
pub struct ActiveWorkspaceState {
    inner: std::sync::RwLock<Workspace>,
}

impl ActiveWorkspaceState {
    /// 创建缓存
    pub fn new(workspace: Workspace) -> Self {
        Self {
            inner: std::sync::RwLock::new(workspace),
        }
    }

    /// 读取当前激活工作区（克隆）
    pub fn current(&self) -> Workspace {
        self.inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 替换当前激活工作区
    pub fn replace(&self, workspace: Workspace) {
        *self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace;
    }
}

/// 返回给前端的当前工作区视图
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceState {
    /// 当前激活工作区 ID（GUI 进程内缓存值）
    pub active_workspace_id: String,
    /// 注册表中的全部工作区
    pub workspaces: Vec<Workspace>,
    /// 当前激活工作区的本机私有数据目录（数据源连接等）
    pub active_data_dir: String,
}

fn snapshot_state(state: &ActiveWorkspaceState) -> Result<WorkspaceState, String> {
    let registry: WorkspaceRegistry = workspace_registry::load_registry()?
        .ok_or_else(|| "workspace registry not found".to_string())?;
    let active = state.current();
    let data_dir = workspace_registry::workspace_data_dir(&active.id)?;
    std::fs::create_dir_all(&data_dir).map_err(|e| {
        format!(
            "failed to create workspace data directory {}: {e}",
            data_dir.display()
        )
    })?;
    Ok(WorkspaceState {
        active_workspace_id: active.id,
        workspaces: registry.workspaces,
        active_data_dir: data_dir.to_string_lossy().to_string(),
    })
}

/// 获取当前工作区状态
#[tauri::command]
pub fn get_workspace_state(
    state: State<'_, ActiveWorkspaceState>,
) -> Result<WorkspaceState, String> {
    snapshot_state(&state)
}

/// 新建工作区（不切换激活工作区）
#[tauri::command]
pub fn create_workspace(
    state: State<'_, ActiveWorkspaceState>,
    name: String,
    flows_dir: String,
    environments_dir: Option<String>,
    reports_dir: Option<String>,
) -> Result<WorkspaceState, String> {
    workspace_registry::create_workspace(
        &name,
        &flows_dir,
        environments_dir.as_deref(),
        reports_dir.as_deref(),
    )?;
    snapshot_state(&state)
}

/// 更新工作区路径；更新的是激活工作区时同步执行期目录覆盖
#[tauri::command]
pub fn update_workspace(
    app: tauri::AppHandle,
    state: State<'_, ActiveWorkspaceState>,
    id: String,
    flows_dir: String,
    environments_dir: String,
    reports_dir: String,
) -> Result<WorkspaceState, String> {
    let updated = workspace_registry::update_workspace_paths(
        &id,
        &flows_dir,
        &environments_dir,
        &reports_dir,
    )?;
    if id == state.current().id {
        state.replace(updated);
        crate::sync_flows_dir_override(&app);
        crate::sync_environments_dir_override(&app);
    }
    snapshot_state(&state)
}

/// 删除工作区注册项（不删除磁盘文件；禁止删除激活项或最后一个工作区）
#[tauri::command]
pub fn delete_workspace(
    state: State<'_, ActiveWorkspaceState>,
    id: String,
) -> Result<WorkspaceState, String> {
    workspace_registry::delete_workspace(&id)?;
    snapshot_state(&state)
}

/// 切换激活工作区
///
/// 有流程 / 调试 / 压测 / 数据集执行或 Ingress 监听运行中时拒绝切换。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn switch_workspace(
    app: tauri::AppHandle,
    state: State<'_, ActiveWorkspaceState>,
    id: String,
    exec_state: State<'_, ExecutionSessionManager>,
    dataset_state: State<'_, DatasetExecutionSessionManager>,
    debug_state: State<'_, Arc<Mutex<DebugSessionManager>>>,
    stress_state: State<'_, Arc<flow_engine::stress_test::StressTestSessionManager>>,
    ingress_state: State<'_, Arc<flow_engine::ingress::IngressManager>>,
) -> Result<WorkspaceState, String> {
    let debug_busy = debug_state.lock().await.command_sender.is_some();
    let ingress_busy = !ingress_state.get_active_ports().await.is_empty();
    if exec_state.is_busy()
        || dataset_state.is_busy()
        || debug_busy
        || stress_state.is_running().await
        || ingress_busy
    {
        return Err(
            "Cannot switch workspace while a flow, debug session, stress test, dataset execution, or ingress listener is active"
                .to_string(),
        );
    }
    let workspace = workspace_registry::switch_active_workspace(&id)?;
    state.replace(workspace);
    crate::sync_flows_dir_override(&app);
    crate::sync_environments_dir_override(&app);
    snapshot_state(&state)
}
