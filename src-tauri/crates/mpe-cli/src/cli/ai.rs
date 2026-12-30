//! `mpe ai` — headless AI agent over the host-side `ReAct` runtime.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use flow_engine::ai::{
    cli_active_state_summary, spawn_agent_run, tool_definitions, AgentHost, AgentRunConfig,
    AgentRunOutcome, AgentToolMode, AiAgentEvent, AiMessage, AiMessageRole, AiPendingAction,
    AiProviderConfig, DatasourceConfigFile, DatasourceConnection, HostToolContext, OpenAiClient,
    PendingResolution, RunControl,
};
use flow_engine::registry::NodeRegistry;
use serde_json::{json, Value};
use tokio::sync::watch;

use super::config::AppConfig;
use super::{output, CliError};

/// Parsed arguments for the `mpe ai` subcommand.
pub struct AiArgs {
    /// User prompt.
    pub prompt: String,
    /// Workspace directory (defaults to cwd).
    pub workspace: Option<PathBuf>,
    /// Flow file to load as active flow.
    pub flow: Option<PathBuf>,
    /// Forward to GUI instead of headless execution.
    pub gui: bool,
    /// Base URL override.
    pub base_url: Option<String>,
    /// API key override.
    pub api_key: Option<String>,
    /// Model override.
    pub model: Option<String>,
    /// Max iterations override.
    pub max_iterations: Option<u32>,
    /// Fail unless verification passed.
    pub require_verified: bool,
    /// Approve high-risk tools automatically.
    pub yes: bool,
    /// Datasource connections JSON file.
    pub datasource_config: Option<PathBuf>,
    /// Active environment name.
    pub env: Option<String>,
}

/// Result of a headless run (JSON payload + resolved iteration limit).
pub struct HeadlessRun {
    /// JSON result payload.
    pub json: Value,
    /// Max iterations used.
    pub max_iterations: u32,
}

struct CliAgentHost {
    ctx: Arc<HostToolContext>,
    yes: bool,
    trusted: AtomicBool,
    quiet: bool,
    workspace: PathBuf,
    summary: Mutex<String>,
    control: Mutex<Option<Weak<RunControl>>>,
}

impl CliAgentHost {
    fn new(
        ctx: Arc<HostToolContext>,
        yes: bool,
        quiet: bool,
        workspace: PathBuf,
        initial_summary: String,
    ) -> Self {
        Self {
            ctx,
            yes,
            trusted: AtomicBool::new(yes),
            quiet,
            workspace,
            summary: Mutex::new(initial_summary),
            control: Mutex::new(None),
        }
    }

    fn lock_control(&self) -> Option<Arc<RunControl>> {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(Weak::upgrade)
    }

    /// 流程编辑类工具：GUI 运行中时路由给 GUI 前端执行（单写者），并刷新本地上下文
    async fn execute_tool_routed(&self, tool_name: &str, args: Value) -> Result<Value, String> {
        const GUI_ROUTED_TOOLS: &[&str] = &[
            "add_node",
            "update_node_config",
            "connect_nodes",
            "disconnect_nodes",
            "delete_nodes",
            "clear_canvas",
            "batch_create_pipeline",
            "auto_layout",
            "generate_or_update_script",
            "set_flow_variable",
            "remove_flow_variable",
            "save_current_flow",
        ];

        if GUI_ROUTED_TOOLS.contains(&tool_name) {
            let flow = { self.ctx.active_flow.read().await.clone() };
            let has_path = { self.ctx.active_flow_path.read().await.is_some() };
            if let (Some(flow), true) = (flow, has_path) {
                if let Some(gui) = flow_engine::gui_bridge::find_running_gui().await {
                    let request = flow_engine::gui_bridge::ToolCallRequest {
                        flow_uuid: Some(flow.uuid.clone()),
                        flows_dir: Some(self.ctx.flows_dir.to_string_lossy().to_string()),
                        tool: tool_name.to_string(),
                        arguments: args.clone(),
                    };
                    let outcome = flow_engine::gui_bridge::send_tool_call(&gui, &request)
                        .await
                        .map_err(|e| e.to_string())?;
                    if !outcome.ok {
                        return Err(outcome
                            .error
                            .unwrap_or_else(|| "GUI tool call failed".to_string()));
                    }
                    // 从磁盘刷新上下文，使后续 headless 读工具看到 GUI 已保存的最新流程
                    let (flow_file, path) =
                        flow_engine::storage::load_flow_file_with_path(&flow.uuid, &self.ctx.flows_dir)?;
                    *self.ctx.active_flow.write().await = Some(flow_file.flow);
                    *self.ctx.active_flow_path.write().await = Some(path);
                    self.refresh_summary().await;
                    return Ok(outcome
                        .result
                        .unwrap_or_else(|| serde_json::json!({ "success": true })));
                }
            }
        }

        self.ctx.execute_tool(tool_name, args).await
    }

    async fn refresh_summary(&self) {
        let flow = { self.ctx.active_flow.read().await.clone() };
        let env = { self.ctx.active_environment.read().await.clone() };
        let path = { self.ctx.active_flow_path.read().await.clone() };
        let summary = cli_active_state_summary(
            flow.as_ref(),
            env.as_deref(),
            &self.workspace,
            path.as_deref(),
        );
        *self.summary.lock().unwrap_or_else(|e| e.into_inner()) = summary;
    }
}

#[async_trait]
impl AgentHost for CliAgentHost {
    async fn dispatch_tool(&self, tool_name: &str, args: Value) -> Result<Value, String> {
        if let Some(control) = self.lock_control() {
            let result = tokio::select! {
                res = self.execute_tool_routed(tool_name, args) => res,
                _ = control.wait_session_cancelled() => {
                    return Err("Execution aborted by user.".to_string());
                }
            };
            self.refresh_summary().await;
            result
        } else {
            let result = self.execute_tool_routed(tool_name, args).await;
            self.refresh_summary().await;
            result
        }
    }

    async fn request_resolution(&self, action: &AiPendingAction) -> PendingResolution {
        if action.tool_name == "ask_user" {
            use std::io::IsTerminal;
            if std::io::stdin().is_terminal() {
                let question = action
                    .args
                    .get("question")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                eprintln!("{}", question);
                if let Some(options) = action.args.get("options").and_then(|v| v.as_array()) {
                    let opts: Vec<String> = options
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                    if !opts.is_empty() {
                        eprintln!("Options: {}", opts.join(", "));
                    }
                }
                let (tx, rx) = tokio::sync::oneshot::channel();
                std::thread::spawn(move || {
                    let mut line = String::new();
                    let _ = std::io::stdin().read_line(&mut line);
                    let _ = tx.send(line);
                });
                let line = if let Some(control) = self.lock_control() {
                    tokio::select! {
                        res = rx => res.unwrap_or_default(),
                        _ = control.wait_session_cancelled() => {
                            return PendingResolution {
                                approved: false,
                                user_response: None,
                            };
                        }
                    }
                } else {
                    rx.await.unwrap_or_default()
                };
                return PendingResolution {
                    approved: true,
                    user_response: Some(line.trim_end_matches(['\r', '\n']).to_string()),
                };
            }
            return PendingResolution {
                approved: false,
                user_response: None,
            };
        }
        if self.yes {
            PendingResolution {
                approved: true,
                user_response: None,
            }
        } else {
            eprintln!(
                "[mpe ai] High-risk tool '{}' rejected (pass --yes to approve): {}",
                action.tool_name, action.description
            );
            PendingResolution {
                approved: false,
                user_response: None,
            }
        }
    }

    fn attach_control(&self, control: &Arc<RunControl>) {
        *self.control.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(control));
    }

    fn emit(&self, event: AiAgentEvent) {
        if self.quiet {
            return;
        }
        match event {
            AiAgentEvent::ToolCallStarted { tool_call_id } => {
                eprintln!("[mpe ai] tool call started: {}", tool_call_id);
            }
            AiAgentEvent::RunFinished { reason, error, .. } => {
                eprintln!(
                    "[mpe ai] run finished: {:?}{}",
                    reason,
                    error
                        .map(|e| format!(" ({})", e))
                        .unwrap_or_default()
                );
            }
            _ => {}
        }
    }

    fn is_trusted(&self) -> bool {
        self.yes || self.trusted.load(Ordering::SeqCst)
    }

    fn active_state_summary(&self) -> String {
        self.summary
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn mark_trusted(&self) {
        self.trusted.store(true, Ordering::SeqCst);
    }

    fn set_trusted(&self, trust: bool) {
        self.trusted.store(trust, Ordering::SeqCst);
    }
}

fn resolve_provider(args: &AiArgs, app_config: &AppConfig) -> Result<AiProviderConfig, CliError> {
    let base_url = args
        .base_url
        .clone()
        .or_else(|| app_config.ai.base_url.clone())
        .unwrap_or_default()
        .trim()
        .to_string();
    let model = args
        .model
        .clone()
        .or_else(|| app_config.ai.model.clone())
        .unwrap_or_default()
        .trim()
        .to_string();
    if base_url.is_empty() || model.is_empty() {
        return Err(CliError::InvalidArgs(
            "Missing AI provider config: pass --base-url/--model, set MPE_AI_BASE_URL/MPE_AI_MODEL, or add [ai] to config.toml"
                .to_string(),
        ));
    }
    let api_key = args
        .api_key
        .clone()
        .or_else(|| app_config.ai.api_key.clone())
        .unwrap_or_default();
    Ok(AiProviderConfig {
        base_url,
        api_key,
        model,
        temperature: app_config.ai.temperature,
        max_tokens: app_config.ai.max_tokens,
        ..AiProviderConfig::default()
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Execute `mpe ai` and print/format the result.
pub async fn execute(
    format: &str,
    args: AiArgs,
    registry: Arc<NodeRegistry>,
    plugin_manager: super::PluginManagerHandle,
    cancel_rx: watch::Receiver<bool>,
    exec_policy: &super::ExecPolicyHandle,
) -> Result<(), CliError> {
    let run = run_headless_with_quiet(
        &args,
        registry,
        plugin_manager,
        cancel_rx,
        exec_policy,
        format == "json",
    )
    .await?;
    let value = run.json;
    let reason = value
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    match reason.as_str() {
        "error" => {
            let message = value
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("AI run failed")
                .to_string();
            return Err(CliError::Execution {
                message,
                data: Some(value),
            });
        }
        "iteration_limit" => {
            return Err(CliError::execution(format!(
                "AI agent reached the maximum iteration limit ({})",
                run.max_iterations
            )));
        }
        "stopped" => {
            return Err(CliError::Execution {
                message: "AI run stopped".to_string(),
                data: Some(value),
            });
        }
        _ => {}
    }
    if args.require_verified {
        let status = value
            .get("verification")
            .and_then(|v| v.get("status"))
            .and_then(|v| v.as_str());
        if status != Some("passed") {
            return Err(CliError::Execution {
                message: "AI run completed but flow verification did not pass".to_string(),
                data: Some(value),
            });
        }
    }
    if format == "json" {
        output::output_json(&output::CliOutput::success(value));
    } else {
        if let Some(final_message) = value.get("final_message").and_then(|v| v.as_str()) {
            if !final_message.is_empty() {
                println!("{}", final_message);
            }
        }
        let verification_status = value
            .get("verification")
            .and_then(|v| v.get("status"))
            .and_then(|v| v.as_str())
            .unwrap_or("not_run");
        println!("Status: {} | Verification: {}", reason, verification_status);
    }
    Ok(())
}

/// Run the headless agent and return its JSON payload.
pub async fn run_headless(
    args: &AiArgs,
    registry: Arc<NodeRegistry>,
    plugin_manager: super::PluginManagerHandle,
    cancel_rx: watch::Receiver<bool>,
    exec_policy: &super::ExecPolicyHandle,
) -> Result<HeadlessRun, CliError> {
    run_headless_with_quiet(args, registry, plugin_manager, cancel_rx, exec_policy, true).await
}

async fn run_headless_with_quiet(
    args: &AiArgs,
    registry: Arc<NodeRegistry>,
    plugin_manager: super::PluginManagerHandle,
    cancel_rx: watch::Receiver<bool>,
    exec_policy: &super::ExecPolicyHandle,
    quiet: bool,
) -> Result<HeadlessRun, CliError> {
    #[cfg(not(feature = "local-exec"))]
    {
        let _ = (args, registry, plugin_manager, cancel_rx, exec_policy, quiet);
        return Err(CliError::InvalidArgs(
            "mpe ai headless mode requires the local-exec feature".to_string(),
        ));
    }
    #[cfg(feature = "local-exec")]
    {
        use tokio::sync::RwLock;

        let app_config = AppConfig::load().map_err(CliError::Config)?;
        flow_engine::storage::set_flows_dir_override(Some(app_config.flows_dir.clone()));
        flow_engine::storage::set_environments_dir_override(Some(
            app_config.environments_dir.clone(),
        ));

        let provider = resolve_provider(args, &app_config)?;
        let max_iterations = args
            .max_iterations
            .or(app_config.ai.max_iterations)
            .unwrap_or(20)
            .clamp(5, 100);

        let ws_raw = args
            .workspace
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let workspace_dir = std::fs::canonicalize(&ws_raw).map_err(|_| {
            CliError::InvalidArgs(format!(
                "Workspace directory does not exist: {}",
                ws_raw.display()
            ))
        })?;
        if !workspace_dir.is_dir() {
            return Err(CliError::InvalidArgs(format!(
                "Workspace directory is not a directory: {}",
                workspace_dir.display()
            )));
        }

        let (active_flow, active_flow_path) = match &args.flow {
            Some(flow_path) => {
                if !flow_path.exists() {
                    return Err(CliError::InvalidArgs(format!(
                        "Flow file not found: {}",
                        flow_path.display()
                    )));
                }
                let abs = std::fs::canonicalize(flow_path).unwrap_or_else(|_| flow_path.clone());
                let flow = flow_engine::storage::load_flow(&abs.to_string_lossy()).map_err(|e| {
                    CliError::Execution {
                        message: format!("Failed to load flow: {}", e),
                        data: None,
                    }
                })?;
                (Some(flow), Some(abs))
            }
            None => (None, None),
        };

        let mut datasource_connections: HashMap<String, DatasourceConnection> = HashMap::new();
        if let Some(cfg_path) = &args.datasource_config {
            let content = std::fs::read_to_string(cfg_path).map_err(|e| {
                CliError::InvalidArgs(format!(
                    "Failed to read datasource config {}: {}",
                    cfg_path.display(),
                    e
                ))
            })?;
            let parsed: DatasourceConfigFile = serde_json::from_str(&content).map_err(|e| {
                CliError::InvalidArgs(format!(
                    "Invalid datasource config {}: {}",
                    cfg_path.display(),
                    e
                ))
            })?;
            for conn in parsed.connections {
                datasource_connections.insert(conn.id.clone(), conn);
            }
        }

        let policy: Arc<flow_engine::exec::ExecPolicy> = Arc::clone(exec_policy);
        let registry_lock = Arc::new(RwLock::new(registry));
        #[cfg(feature = "plugin-manager")]
        let plugin_manager_lock = Arc::new(RwLock::new(plugin_manager));
        #[cfg(not(feature = "plugin-manager"))]
        let plugin_manager_lock: Arc<RwLock<Option<Arc<flow_engine::ai::PluginManager>>>> = {
            let _ = &plugin_manager;
            Arc::new(RwLock::new(None))
        };
        let marketplace_url = std::env::var("MPE_PLUGIN_REGISTRY")
            .unwrap_or_else(|_| "https://multi-protocol-flow.github.io/mpe-plugin-registry".to_string());
        let ctx = Arc::new(HostToolContext::new(
            app_config.flows_dir.clone(),
            app_config.environments_dir.clone(),
            app_config.plugins_dir.clone(),
            Some(workspace_dir.clone()),
            registry_lock,
            plugin_manager_lock,
            policy,
            marketplace_url,
            datasource_connections,
        ));
        if let Some(flow) = active_flow {
            *ctx.active_flow.write().await = Some(flow);
        }
        if let Some(path) = &active_flow_path {
            *ctx.active_flow_path.write().await = Some(path.clone());
        }
        let active_env = args
            .env
            .clone()
            .filter(|s| !s.trim().is_empty());
        *ctx.active_environment.write().await = active_env.clone();

        let initial_summary = cli_active_state_summary(
            ctx.active_flow.read().await.as_ref(),
            active_env.as_deref(),
            &workspace_dir,
            active_flow_path.as_deref(),
        );
        let host = Arc::new(CliAgentHost::new(
            ctx.clone(),
            args.yes,
            quiet,
            workspace_dir.clone(),
            initial_summary.clone(),
        ));

        let timestamp = now_ms();
        let user_message = AiMessage {
            id: format!("msg_{}_user", timestamp),
            role: AiMessageRole::User,
            content: args.prompt.clone(),
            timestamp,
            ..AiMessage::default()
        };
        let config = AgentRunConfig {
            provider,
            tools: tool_definitions(AgentToolMode::Cli),
            max_iterations,
            always_trust_high_risk: args.yes,
            steer_prefix: "User follow-up:".to_string(),
            custom_system_prompt: None,
            active_state_summary: initial_summary,
            history: vec![user_message],
            model_client: Arc::new(OpenAiClient::new()),
        };

        let (control, mut handle) = spawn_agent_run(config, host);
        let outcome: AgentRunOutcome = {
            let mut cancel_rx = cancel_rx;
            tokio::select! {
                res = &mut handle => res.map_err(|e| CliError::execution(format!("AI run task failed: {}", e)))?,
                _ = async {
                    while !*cancel_rx.borrow() {
                        if cancel_rx.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                } => {
                    control.stop();
                    handle.await.map_err(|e| CliError::execution(format!("AI run task failed: {}", e)))?
                }
            }
        };

        let value = json!({
            "reason": serde_json::to_value(outcome.reason).unwrap_or(Value::Null),
            "final_message": outcome.final_message,
            "verification": outcome.verification,
            "error": outcome.error,
        });
        Ok(HeadlessRun {
            json: value,
            max_iterations,
        })
    }
}

