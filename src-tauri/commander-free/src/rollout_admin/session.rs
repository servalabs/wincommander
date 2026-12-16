// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_admin/session.rs
//
// The pure half of administrator mode: policy decisions and the session state machine. Nothing
// here touches Windows, the clock or Tauri; every method takes the time, so tests inject it.

use serde_json::Value;
use wincmd_rollout::{AdminModeEnd, AdminModeStatus, EffectivePolicy, ADMIN_MODE_DEFAULT_IDLE_MINUTES};

/// Monotonic milliseconds. Injected in tests; `now_ms()` supplies it at run time.
pub type Millis = u64;

/// Shown to staff whenever a feature hidden by policy is refused by the backend.
pub const HIDDEN_BY_POLICY_MESSAGE: &str =
    "This feature is turned off by your organisation. Ask your administrator.";

/// The value of a flag policy name, when it is set by either layer. `None` = not set.
pub fn policy_flag(policy: &EffectivePolicy, name: &str) -> Option<bool> {
    match policy.values.get(name).map(|entry| &entry.value) {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::Number(number)) => number.as_u64().map(|v| v != 0),
        _ => None,
    }
}

/// `AdminModeAllowed` = 0 removes "Unlock as administrator". Default allowed.
pub fn admin_mode_allowed(policy: &EffectivePolicy) -> bool {
    policy_flag(policy, "AdminModeAllowed").unwrap_or(true)
}

/// `AdminModeIdleMinutes` (1-60). Default 10. An out-of-range value was already dropped by the merge.
pub fn idle_minutes(policy: &EffectivePolicy) -> u32 {
    policy
        .values
        .get("AdminModeIdleMinutes")
        .and_then(|entry| entry.value.as_u64())
        .filter(|minutes| (1..=60).contains(minutes))
        .map_or(ADMIN_MODE_DEFAULT_IDLE_MINUTES, |minutes| minutes as u32)
}

/// A PC is "managed" for the staff profile (Lane 4's definition, kept at integration) when ANY of:
/// - one of the three contract hide flags is on: `HideLockdown`, `HideShred`, `HideTraceWipes`;
/// - `EnableMachineMode` is on (the rollout provisioned it);
/// - `UpdateSharePath` is set (IT delivers updates from a share).
///
/// The managed profile means: Casual persona and Guided interface, no tour, no update prompts, the
/// four staff-hidden panels, no launch-time administrator prompt, and the "Unlock as administrator"
/// button. A PC with only `LockTelemetryOff`, `ForceSecureDNS`, `RequireStartupPin` and the like is
/// not moved into that profile: those values only lock their own switches. The narrow panel flags
/// (`HideSavedSitesPanel`, `HideFlowsPanel`, `HideProductivityPanel`) and `ForceCasualPersona`,
/// `ForceGuidedInterface`, `SkipFirstRunTour`, `UpdatesManagedByIT` act on their own item through the
/// settings overlay and deliberately do not switch the whole PC into the staff profile.
/// Mirrored in `src/lib/rolloutPolicy.ts` (`isManagedProfile`); change both together.
pub fn is_managed_profile(policy: &EffectivePolicy) -> bool {
    HiddenFeature::ALL.iter().any(|feature| feature_hidden(policy, *feature))
        || policy_flag(policy, "EnableMachineMode") == Some(true)
        || matches!(
            policy.values.get("UpdateSharePath").map(|entry| &entry.value),
            Some(Value::String(text)) if !text.trim().is_empty()
        )
}

/// True when a policy hides pages or panels without making the PC "managed": the narrow panel flags
/// (HideSavedSitesPanel, HideFlowsPanel, HideProductivityPanel) or a HiddenPages list that names a page. The staff profile stays off, but
/// an administrator must still be able to reveal the pages, so administrator mode applies.
pub fn hides_content(policy: &EffectivePolicy) -> bool {
    crate::gpo_policy::pages::table()
        .narrow_flags
        .keys()
        .any(|name| policy_flag(policy, name) == Some(true))
        || !crate::gpo_policy::pages::hidden_pages_setting(policy).hidden.is_empty()
}

/// Does administrator mode exist on this PC? On a managed PC, and on a PC where a policy hides pages.
/// `is_managed_profile` is unchanged: it alone decides the staff profile.
pub fn admin_mode_applies(policy: &EffectivePolicy) -> bool {
    is_managed_profile(policy) || hides_content(policy)
}

/// The three feature groups policy can hide from staff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiddenFeature {
    /// Lockdown and Full Lockdown.
    Lockdown,
    /// Shred (panel, shortcuts, Explorer menu entries).
    Shred,
    /// Trace wipes.
    TraceWipes,
}

impl HiddenFeature {
    pub const ALL: [HiddenFeature; 3] =
        [HiddenFeature::Lockdown, HiddenFeature::Shred, HiddenFeature::TraceWipes];

    pub fn policy_name(self) -> &'static str {
        match self {
            HiddenFeature::Lockdown => "HideLockdown",
            HiddenFeature::Shred => "HideShred",
            HiddenFeature::TraceWipes => "HideTraceWipes",
        }
    }
}

/// Is the feature hidden by policy (before administrator mode is considered)?
pub fn feature_hidden(policy: &EffectivePolicy, feature: HiddenFeature) -> bool {
    policy_flag(policy, feature.policy_name()) == Some(true)
}

/// The backend decision for a hidden-feature command. The UI is not the control: staff who call
/// the command directly get this refusal. Administrator mode lets the call through; it does not
/// change any locked value.
pub fn feature_decision(
    policy: &EffectivePolicy,
    feature: HiddenFeature,
    admin_active: bool,
) -> Result<(), String> {
    if feature_hidden(policy, feature) && !admin_active {
        Err(HIDDEN_BY_POLICY_MESSAGE.to_string())
    } else {
        Ok(())
    }
}

/// Should an elevated copy count as an administrator session at once? Only on a managed PC; an
/// elevated copy on an ordinary PC is just the app running elevated, as it always was.
pub fn should_auto_start(elevated: bool, managed: bool) -> bool {
    elevated && managed
}

// ---------------------------------------------------------------------------------------------
// The pure state machine
// ---------------------------------------------------------------------------------------------

/// What the watcher sees each second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub window_visible: bool,
    pub workstation_locked: bool,
}

#[derive(Debug, Default)]
pub struct AdminSession {
    active: bool,
    started_once: bool,
    last_activity: Millis,
    idle_ms: u64,
    /// The window must have been seen once before "not visible" counts as closed: an elevated
    /// copy started minimised to the tray is not a closed window.
    seen_visible: bool,
    last_end: Option<AdminModeEnd>,
}

impl AdminSession {
    pub const fn new() -> Self {
        Self {
            active: false,
            started_once: false,
            last_activity: 0,
            idle_ms: ADMIN_MODE_DEFAULT_IDLE_MINUTES as u64 * 60_000,
            seen_visible: false,
            last_end: None,
        }
    }

    pub fn started_once(&self) -> bool {
        self.started_once
    }

    pub fn start(&mut self, now: Millis, idle_minutes: u32) {
        self.active = true;
        self.started_once = true;
        self.last_activity = now;
        self.seen_visible = false;
        self.last_end = None;
        self.set_idle_minutes(idle_minutes);
    }

    /// A policy change applies to a running session (a shorter limit takes effect at once).
    pub fn set_idle_minutes(&mut self, minutes: u32) {
        self.idle_ms = u64::from(minutes.clamp(1, 60)) * 60_000;
    }

    /// Keyboard or mouse input in the window. Ignored when no session runs.
    pub fn touch(&mut self, now: Millis) {
        if self.active {
            self.last_activity = self.last_activity.max(now);
        }
    }

    pub fn end(&mut self, reason: AdminModeEnd) -> bool {
        let was_active = self.active;
        if was_active {
            self.active = false;
            self.last_end = Some(reason);
        }
        was_active
    }

    /// The watcher's step. Returns the reason when this step ended the session.
    /// Order: lock, then window, then idle, so the most specific cause is reported.
    pub fn tick(&mut self, now: Millis, seen: Observation) -> Option<AdminModeEnd> {
        if !self.active {
            return None;
        }
        if seen.window_visible {
            self.seen_visible = true;
        }
        let reason = if seen.workstation_locked {
            Some(AdminModeEnd::Locked)
        } else if self.seen_visible && !seen.window_visible {
            Some(AdminModeEnd::WindowClosed)
        } else if self.idle_elapsed(now) {
            Some(AdminModeEnd::Idle)
        } else {
            None
        };
        if let Some(reason) = reason {
            self.end(reason);
        }
        reason
    }

    fn idle_elapsed(&self, now: Millis) -> bool {
        now.saturating_sub(self.last_activity) >= self.idle_ms
    }

    /// Whether a guarded command may run right now. Evaluates the idle limit itself, so the
    /// backend does not depend on the watcher having ticked.
    pub fn is_active(&mut self, now: Millis) -> bool {
        if self.active && self.idle_elapsed(now) {
            self.end(AdminModeEnd::Idle);
        }
        self.active
    }

    pub fn status(&mut self, now: Millis, available: bool) -> AdminModeStatus {
        let active = self.is_active(now);
        AdminModeStatus {
            active,
            available,
            idle_minutes: Some((self.idle_ms / 60_000) as u32),
            last_end: if active { None } else { self.last_end },
        }
    }
}
