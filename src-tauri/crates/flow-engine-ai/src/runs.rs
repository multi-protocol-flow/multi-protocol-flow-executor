//! Active run registry used by the GUI commands to route control messages.

use crate::loop_::{spawn_agent_run, AgentHost, AgentRunConfig, RunControl};
use crate::wire::AgentCommand;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Registry of currently active AI runs keyed by run id.
#[derive(Clone, Default)]
pub struct RunRegistry {
    runs: Arc<Mutex<HashMap<String, Arc<RunControl>>>>,
}

impl RunRegistry {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<RunControl>>> {
        self.runs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start a run. Fails when `run_id` is already active.
    pub fn start(
        &self,
        run_id: String,
        config: AgentRunConfig,
        host: Arc<dyn AgentHost>,
    ) -> Result<(), String> {
        let mut runs = self.lock();
        if runs.contains_key(&run_id) {
            return Err(format!("AI run already active: {}", run_id));
        }
        let (control, handle) = spawn_agent_run(config, host);
        runs.insert(run_id.clone(), control);
        drop(runs);
        let runs = self.runs.clone();
        tokio::spawn(async move {
            let _ = handle.await;
            runs.lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&run_id);
        });
        Ok(())
    }

    /// Route a command to an active run.
    pub fn apply_command(&self, run_id: &str, cmd: AgentCommand) -> Result<(), String> {
        let control = self
            .lock()
            .get(run_id)
            .cloned()
            .ok_or_else(|| format!("unknown AI run: {}", run_id))?;
        control.apply_command(cmd);
        Ok(())
    }

    /// Stop and clear all active runs (test/exit cleanup).
    pub fn stop_all(&self) {
        let controls: Vec<Arc<RunControl>> = self.lock().drain().map(|(_, c)| c).collect();
        for c in controls {
            c.stop();
        }
    }

    /// Whether a run id is currently registered.
    pub fn is_active(&self, run_id: &str) -> bool {
        self.lock().contains_key(run_id)
    }
}
