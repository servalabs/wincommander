// Contingency key: the shipped emergency key sequence (F12 pressed three times
// within one second) and the steps it runs.
//
// This is the one rule of the retired built-in flow engine that stays. It is
// not a rule engine: it listens for a key sequence through the shared keyboard
// hook and runs the contingency steps. A change the user saved to the
// `contingency` entry of `settings.app.flows` (switched off, another key or
// count, other steps) is still honoured. Nothing else in that list is read.
//
// The behaviour matches the old listener on purpose: every key-down counts
// (including auto-repeat), held modifiers do not matter, there is no
// confirmation of its own, and each step goes through the usual command gates.

#[path = "contingency_rule.rs"]
mod rule;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::services::keyboard_hook::{self, KeyEvent};
use rule::{resolve, Plan, Sequence, Step};

// ── Detection ───────────────────────────────────────────────────────

/// Counts presses of one key inside a sliding time window.
struct Taps {
    sequence: Sequence,
    pressed_at: Vec<Instant>,
}

impl Taps {
    fn new(sequence: Sequence) -> Self {
        Self {
            sequence,
            pressed_at: Vec::new(),
        }
    }

    /// `true` when this key-down completes the sequence.
    fn press(&mut self, key_name: &str, now: Instant) -> bool {
        if !key_name.eq_ignore_ascii_case(&self.sequence.key) {
            return false;
        }
        let window = self.sequence.window;
        self.pressed_at
            .retain(|at| now.duration_since(*at) <= window);
        self.pressed_at.push(now);
        if self.pressed_at.len() < self.sequence.taps as usize {
            return false;
        }
        self.pressed_at.clear();
        true
    }
}

async fn listen(
    keys: &mut UnboundedReceiver<KeyEvent>,
    sequences: Vec<Sequence>,
    mut fire: impl FnMut(),
) {
    let mut counters: Vec<Taps> = sequences.into_iter().map(Taps::new).collect();
    while let Some(event) = keys.recv().await {
        let now = Instant::now();
        for counter in &mut counters {
            if counter.press(&event.key_name, now) {
                fire();
            }
        }
    }
}

// ── Steps ───────────────────────────────────────────────────────────

type StepFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

fn run_step<'a, R, F, N>(step: &'a Step, run: &'a R, notify: &'a N) -> StepFuture<'a>
where
    R: Fn(String, HashMap<String, String>) -> F + Sync,
    F: Future<Output = Result<(), String>> + Send + 'a,
    N: Fn(Value) + Sync,
{
    Box::pin(async move {
        match step {
            Step::Run { command, params } => run(command.clone(), params.clone()).await,
            Step::Notify {
                message,
                severity,
                duration,
            } => {
                notify(json!({ "message": message, "severity": severity, "duration": duration }));
                Ok(())
            }
            Step::Delay(seconds) => {
                tokio::time::sleep(Duration::from_secs(*seconds)).await;
                Ok(())
            }
            Step::Parallel(steps) => {
                let all = steps.iter().map(|step| run_step(step, run, notify));
                let errors: Vec<String> = futures::future::join_all(all)
                    .await
                    .into_iter()
                    .filter_map(Result::err)
                    .collect();
                if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                }
            }
            Step::Unsupported(kind) => Err(format!("a saved {kind} step is no longer supported")),
        }
    })
}

/// Run the steps in order and stop at the first one that fails.
async fn run_steps<'a, R, F, N>(steps: &'a [Step], run: &'a R, notify: &'a N) -> Result<(), String>
where
    R: Fn(String, HashMap<String, String>) -> F + Sync,
    F: Future<Output = Result<(), String>> + Send + 'a,
    N: Fn(Value) + Sync,
{
    for (index, step) in steps.iter().enumerate() {
        run_step(step, run, notify)
            .await
            .map_err(|error| format!("step {} failed: {error}", index + 1))?;
    }
    Ok(())
}

// ── Wiring ──────────────────────────────────────────────────────────

fn has_unsupported(steps: &[Step]) -> bool {
    steps.iter().any(|step| match step {
        Step::Unsupported(_) => true,
        Step::Parallel(nested) => has_unsupported(nested),
        _ => false,
    })
}

fn current_plan() -> Plan {
    match crate::settings::read_settings() {
        Ok(settings) if crate::settings::personal_settings_automation_available() => {
            resolve(&settings.app.flows)
        }
        Ok(_) => Plan::Off("personal settings and secrets are not accessible"),
        Err(_) => Plan::Off("settings could not be read"),
    }
}

async fn fire(app: AppHandle) {
    // Read again: a rule switched off since startup must not run.
    let steps = match current_plan() {
        Plan::Armed { steps, .. } => steps,
        Plan::Off(reason) => {
            crate::log_message_src("warn", "core", &format!("[contingency] not run: {reason}"));
            return;
        }
    };
    crate::log_message_src("warn", "core", "[contingency] key sequence pressed");
    let run = |command: String, params: HashMap<String, String>| {
        let app = app.clone();
        async move {
            crate::backend::run_backend_script(app, command, params)
                .await
                .and_then(crate::backend::check_flow_command_receipt)
        }
    };
    let notify = |payload: Value| {
        let _ = app.emit("flow-notify", payload);
    };
    if let Err(error) = run_steps(&steps, &run, &notify).await {
        crate::log_message_src("error", "core", &format!("[contingency] {error}"));
    }
}

/// Arm the key sequence. Called once from the desktop app's setup.
pub(crate) fn init(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let sequences = match current_plan() {
            Plan::Armed { sequences, steps } => {
                if has_unsupported(&steps) {
                    crate::log_message_src(
                        "warn",
                        "core",
                        "[contingency] the saved rule has a step that can no longer run; the run stops there",
                    );
                }
                sequences
            }
            Plan::Off(reason) => {
                crate::log_message_src("warn", "core", &format!("[contingency] key off: {reason}"));
                return;
            }
        };
        let mut subscription = keyboard_hook::subscribe();
        listen(&mut subscription.rx, sequences, move || {
            tauri::async_runtime::spawn(fire(app.clone()));
        })
        .await;
    });
}

#[cfg(test)]
#[path = "contingency_key_tests.rs"]
mod tests;
