//! mpe workspace 子命令 — 工作区注册表管理（list / current / create / use / delete）
//!
//! 注册表与 GUI 共享（`<data_dir>/workspaces.json`，可用 `MPE_WORKSPACE_REGISTRY` 覆盖）。
//! `use` 只影响后续 CLI 命令与下次 GUI 启动；运行中的 GUI 需在界面内切换。

use super::output::{self, CliOutput};
use super::{CliError, WorkspaceCommands};

/// 执行 workspace 子命令
pub async fn execute(format: &str, command: WorkspaceCommands) -> Result<(), CliError> {
    match command {
        WorkspaceCommands::List => execute_list(format),
        WorkspaceCommands::Current => execute_current(format),
        WorkspaceCommands::Create {
            name,
            flows_dir,
            environments_dir,
            reports_dir,
        } => execute_create(
            format,
            &name,
            &flows_dir,
            environments_dir.as_ref(),
            reports_dir.as_ref(),
        ),
        WorkspaceCommands::Use { workspace } => execute_use(format, &workspace),
        WorkspaceCommands::Delete { workspace } => execute_delete(format, &workspace),
    }
}

fn execute_list(format: &str) -> Result<(), CliError> {
    let registry = flow_engine::workspace_registry::load_registry().map_err(CliError::Config)?;
    let (active_id, workspaces) = match registry {
        Some(reg) => (Some(reg.active_workspace_id), reg.workspaces),
        None => (None, Vec::new()),
    };
    if format == "table" {
        let headers = [
            "ACTIVE",
            "ID",
            "NAME",
            "FLOWS_DIR",
            "ENVIRONMENTS_DIR",
            "REPORTS_DIR",
        ];
        let rows: Vec<Vec<String>> = workspaces
            .iter()
            .map(|w| {
                vec![
                    if active_id.as_deref() == Some(w.id.as_str()) {
                        "*".to_string()
                    } else {
                        String::new()
                    },
                    w.id.clone(),
                    w.name.clone(),
                    w.flows_dir.clone(),
                    w.environments_dir.clone(),
                    w.reports_dir.clone(),
                ]
            })
            .collect();
        print!("{}", output::format_table(&headers, &rows));
        return Ok(());
    }
    output::output_json(&CliOutput::success(serde_json::json!({
        "activeWorkspaceId": active_id,
        "workspaces": workspaces,
    })));
    Ok(())
}

fn execute_current(format: &str) -> Result<(), CliError> {
    let registry = flow_engine::workspace_registry::load_registry().map_err(CliError::Config)?;
    let workspace = match registry {
        Some(reg) => flow_engine::workspace_registry::active_workspace_from(&reg),
        None => {
            return Err(CliError::Config(
                "workspace registry not found".to_string(),
            ))
        }
    };
    if format == "table" {
        let headers = ["ID", "NAME", "FLOWS_DIR", "ENVIRONMENTS_DIR", "REPORTS_DIR"];
        let row = vec![
            workspace.id.clone(),
            workspace.name.clone(),
            workspace.flows_dir.clone(),
            workspace.environments_dir.clone(),
            workspace.reports_dir.clone(),
        ];
        print!("{}", output::format_table(&headers, &[row]));
        return Ok(());
    }
    output::output_json(&CliOutput::success(serde_json::json!({
        "activeWorkspaceId": workspace.id,
        "workspace": workspace,
    })));
    Ok(())
}

fn execute_create(
    format: &str,
    name: &str,
    flows_dir: &std::path::Path,
    environments_dir: Option<&std::path::PathBuf>,
    reports_dir: Option<&std::path::PathBuf>,
) -> Result<(), CliError> {
    let flows_dir = flows_dir.to_string_lossy();
    let env = environments_dir.map(|p| p.to_string_lossy().to_string());
    let reports = reports_dir.map(|p| p.to_string_lossy().to_string());
    let workspace = flow_engine::workspace_registry::create_workspace(
        name,
        &flows_dir,
        env.as_deref(),
        reports.as_deref(),
    )
    .map_err(CliError::Config)?;
    if format == "table" {
        let headers = ["ID", "NAME", "FLOWS_DIR", "ENVIRONMENTS_DIR", "REPORTS_DIR"];
        let row = vec![
            workspace.id.clone(),
            workspace.name.clone(),
            workspace.flows_dir.clone(),
            workspace.environments_dir.clone(),
            workspace.reports_dir.clone(),
        ];
        print!("{}", output::format_table(&headers, &[row]));
        return Ok(());
    }
    output::output_json(&CliOutput::success(&workspace));
    Ok(())
}

fn execute_use(format: &str, key: &str) -> Result<(), CliError> {
    let workspace =
        flow_engine::workspace_registry::switch_active_workspace(key).map_err(CliError::Config)?;
    if format == "table" {
        let headers = ["ACTIVE", "ID", "NAME", "FLOWS_DIR", "ENVIRONMENTS_DIR", "REPORTS_DIR"];
        let row = vec![
            "*".to_string(),
            workspace.id.clone(),
            workspace.name.clone(),
            workspace.flows_dir.clone(),
            workspace.environments_dir.clone(),
            workspace.reports_dir.clone(),
        ];
        print!("{}", output::format_table(&headers, &[row]));
        return Ok(());
    }
    output::output_json(&CliOutput::success(serde_json::json!({
        "activeWorkspaceId": workspace.id,
        "workspace": workspace,
    })));
    Ok(())
}

fn execute_delete(format: &str, key: &str) -> Result<(), CliError> {
    flow_engine::workspace_registry::delete_workspace(key).map_err(CliError::Config)?;
    if format == "table" {
        println!("deleted workspace '{key}'");
        return Ok(());
    }
    output::output_json(&CliOutput::success(
        serde_json::json!({ "deleted": key }),
    ));
    Ok(())
}
