// What the saved settings say about the contingency key: the shipped default,
// or the user's change to the `contingency` entry of `settings.app.flows`.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

const RULE_ID: &str = "contingency";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sequence {
    pub(super) key: String,
    pub(super) taps: u32,
    pub(super) window: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Step {
    Run {
        command: String,
        params: HashMap<String, String>,
    },
    Notify {
        message: String,
        severity: String,
        duration: u64,
    },
    Delay(u64),
    Parallel(Vec<Step>),
    /// A saved step of a kind this version cannot run. It fails, so nothing
    /// after it runs: the old engine could also stop there.
    Unsupported(&'static str),
}

#[derive(Debug, PartialEq)]
pub(super) enum Plan {
    Armed {
        sequences: Vec<Sequence>,
        steps: Vec<Step>,
    },
    Off(&'static str),
}

// ── Stored form ─────────────────────────────────────────────────────

#[derive(Deserialize)]
struct StoredRule {
    enabled: bool,
    triggers: Vec<Value>,
    #[serde(default)]
    conditions: Vec<Value>,
    actions: Vec<StoredAction>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum StoredAction {
    CommandAction {
        command: String,
        #[serde(default)]
        params: Option<HashMap<String, String>>,
    },
    SignalAction {
        #[serde(rename = "targetRole")]
        target_role: String,
        #[serde(rename = "signalType")]
        signal_type: String,
    },
    NotifyAction {
        message: String,
        severity: String,
        duration: Option<u64>,
    },
    DelayAction {
        seconds: u64,
    },
    ParallelGroup {
        actions: Vec<StoredAction>,
    },
    HTTPAction {
        url: String,
    },
    ShellAction {
        script: String,
    },
}

pub(super) fn default_sequence() -> Sequence {
    Sequence {
        key: "F12".to_string(),
        taps: 3,
        window: Duration::from_millis(1000),
    }
}

pub(super) fn command(name: &str) -> Step {
    Step::Run {
        command: name.to_string(),
        params: HashMap::new(),
    }
}

fn signal(target_role: String, signal_type: String) -> Step {
    Step::Run {
        command: "Send-ContingencySignal".to_string(),
        params: HashMap::from([
            ("TargetRole".to_string(), target_role),
            ("SignalType".to_string(), signal_type),
        ]),
    }
}

pub(super) fn default_steps() -> Vec<Step> {
    vec![
        signal("admins".to_string(), "contingency".to_string()),
        command("Disconnect-AllRDPSessions"),
        command("Start-ContingencySequence"),
    ]
}

/// `None` when a saved step is one the old engine refused to arm.
fn step_from(action: StoredAction) -> Option<Step> {
    Some(match action {
        StoredAction::CommandAction { command, params } => {
            if command.trim().is_empty() {
                return None;
            }
            Step::Run {
                command,
                params: params.unwrap_or_default(),
            }
        }
        StoredAction::SignalAction {
            target_role,
            signal_type,
        } => signal(target_role, signal_type),
        StoredAction::NotifyAction {
            message,
            severity,
            duration,
        } => {
            if message.trim().is_empty() {
                return None;
            }
            Step::Notify {
                message,
                severity,
                duration: duration.unwrap_or(4000),
            }
        }
        StoredAction::DelayAction { seconds } => Step::Delay(seconds),
        StoredAction::ParallelGroup { actions } => {
            if actions.is_empty() {
                return None;
            }
            Step::Parallel(actions.into_iter().map(step_from).collect::<Option<_>>()?)
        }
        StoredAction::HTTPAction { url } => {
            if url.trim().is_empty() {
                return None;
            }
            Step::Unsupported("HTTP request")
        }
        StoredAction::ShellAction { script } => {
            if script.trim().is_empty() {
                return None;
            }
            Step::Unsupported("shell script")
        }
    })
}

/// Old repairs for the built-in rule: a renamed command, and an empty command
/// name filled from the shipped step in the same position.
fn repair(index: usize, action: StoredAction) -> StoredAction {
    let StoredAction::CommandAction {
        mut command,
        params,
    } = action
    else {
        return action;
    };
    if command == "Disconnect-OwnRDP" {
        command = "Disconnect-AllRDPSessions".to_string();
    }
    // The first shipped step is the signal, which the old repair never filled in.
    if command.trim().is_empty() && index > 0 {
        if let Some(Step::Run { command: name, .. }) = default_steps().get(index) {
            command = name.clone();
        }
    }
    StoredAction::CommandAction { command, params }
}

/// The key sequences among saved triggers. Other trigger kinds are ignored.
fn sequences_from(triggers: &[Value]) -> Option<Vec<Sequence>> {
    let mut sequences = Vec::new();
    for trigger in triggers {
        if trigger["type"].as_str() != Some("KeySequenceTrigger") {
            continue;
        }
        let key = trigger["key"].as_str()?;
        let taps = u32::try_from(trigger["taps"].as_u64()?).ok()?;
        let window = trigger["windowMs"].as_u64()?;
        if key.trim().is_empty() || taps < 2 || window == 0 {
            return None;
        }
        sequences.push(Sequence {
            key: key.to_string(),
            taps,
            window: Duration::from_millis(window),
        });
    }
    Some(sequences)
}

/// What the stored rule list says about the contingency key.
pub(super) fn resolve(stored: &[Value]) -> Plan {
    let Some(entry) = stored.iter().find(|rule| rule["id"] == RULE_ID) else {
        return Plan::Armed {
            sequences: vec![default_sequence()],
            steps: default_steps(),
        };
    };
    let Ok(rule) = StoredRule::deserialize(entry) else {
        return Plan::Off("the saved contingency rule could not be read");
    };
    if !rule.enabled {
        return Plan::Off("switched off in saved settings");
    }
    if !rule.conditions.is_empty() {
        return Plan::Off("the saved rule has conditions that can no longer be checked");
    }
    let sequences = if rule.triggers.is_empty() {
        vec![default_sequence()]
    } else {
        match sequences_from(&rule.triggers) {
            Some(sequences) if !sequences.is_empty() => sequences,
            Some(_) => return Plan::Off("the saved rule no longer uses a key sequence"),
            None => return Plan::Off("the saved key sequence is not valid"),
        }
    };
    let steps = if rule.actions.is_empty() {
        default_steps()
    } else {
        let steps: Option<Vec<Step>> = rule
            .actions
            .into_iter()
            .enumerate()
            .map(|(index, action)| step_from(repair(index, action)))
            .collect();
        match steps {
            Some(steps) => steps,
            None => return Plan::Off("a saved contingency step is incomplete"),
        }
    };
    Plan::Armed { sequences, steps }
}
