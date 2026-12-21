// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/gpo_policy/model.rs
//
// The policy catalogue: every registry value WinCommander understands, what
// type it is, and which settings it locks. This table is the single source of
// truth; resources/gpo/commander.admx must list exactly these names (a test
// compares the two).
//
// Setting paths are dot-paths into the settings document, camelCase, the same
// scheme `ConfigEpoch.locked_paths` uses ("app.persona").

/// Group Policy hive (machine scope), relative to HKLM.
pub const GP_KEY: &str = r"SOFTWARE\Policies\ServaLabs\WinCommander";
/// Fleet-delivered policy, relative to HKLM. Same value names as Group Policy.
pub const FLEET_KEY: &str = r"SOFTWARE\ServaLabs\WinCommander\FleetPolicy";
/// Subkey (under either root) holding generic "lock setting X to V" entries.
pub const LOCKED_SETTINGS_SUBKEY: &str = "LockedSettings";

/// Display string for the Group Policy source (kept stable for the UI).
pub const GP_SOURCE_LABEL: &str = "HKLM\\SOFTWARE\\Policies\\ServaLabs\\WinCommander";

/// Virtual list setting: finding ids that Fix All must skip. Not stored in the
/// user's settings; the frontend reads it from the lock state.
pub const FIX_ALL_EXCLUSIONS_PATH: &str = "app.fixAllExcludedFindingIds";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// REG_DWORD, non-zero is true. Effects apply only when true; a 0 is still
    /// "set" (it wins over Fleet) but locks nothing.
    Flag,
    /// REG_DWORD within an inclusive range.
    Count { min: u32, max: u32 },
    /// REG_SZ / REG_EXPAND_SZ, at most `max_len` characters.
    Text { max_len: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    Bool(bool),
    Str(&'static str),
    /// The policy's own (validated) string value.
    FromPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The setting is replaced by a fixed value while the policy is enforced.
    Set { path: &'static str, value: Forced },
    /// The listed items are forced into a list setting; the user's own items
    /// are kept and remain editable.
    Require {
        path: &'static str,
        items: &'static [&'static str],
    },
}

impl Effect {
    pub fn path(&self) -> &'static str {
        match self {
            Effect::Set { path, .. } | Effect::Require { path, .. } => path,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PolicyDef {
    pub name: &'static str,
    pub kind: Kind,
    /// May the Fleet layer set it? Provisioning inputs may not.
    pub fleet_settable: bool,
    pub effects: &'static [Effect],
}

const fn flag(name: &'static str, effects: &'static [Effect]) -> PolicyDef {
    PolicyDef {
        name,
        kind: Kind::Flag,
        fleet_settable: true,
        effects,
    }
}

const fn text(name: &'static str, fleet_settable: bool, effects: &'static [Effect]) -> PolicyDef {
    PolicyDef {
        name,
        kind: Kind::Text { max_len: 1024 },
        fleet_settable,
        effects,
    }
}

const fn require(path: &'static str, items: &'static [&'static str]) -> Effect {
    Effect::Require { path, items }
}

const fn set_bool(path: &'static str, v: bool) -> Effect {
    Effect::Set {
        path,
        value: Forced::Bool(v),
    }
}

const fn set_str(path: &'static str, v: &'static str) -> Effect {
    Effect::Set {
        path,
        value: Forced::Str(v),
    }
}

pub const HIDDEN_PANELS_PATH: &str = "app.permanentlyHiddenPanels";
pub const HIDDEN_ACTIONS_PATH: &str = "app.hiddenSidebarActions";
/// The settings object every DNS control writes under (`DnsSettings`).
pub const DNS_SETTINGS_PATH: &str = "ideal.network.dns";

/// The Wi-Fi Guard switch. EnforceWifiGuard overlays it ON for whoever reads the effective value
/// (the screens and the guard's start-up loop); the stored value is never rewritten.
pub const WIFI_GUARD_ENABLED_PATH: &str = "ideal.network.wifiGuard.enabled";

/// The first 13 rows are the 3.7.0 contract registry
/// (`wincmd_rollout::POLICY_REGISTRY`; a test keeps them identical). The rest
/// are Lane 3 additions that the contract registry does not list yet.
pub const POLICIES: &[PolicyDef] = &[
    flag(
        "LockTelemetryOff",
        &[set_bool("ideal.privacy.telemetry.windowsDisabled", true)],
    ),
    // The URL is the resolver the administrator wants. What is locked is the real DNS settings
    // object (provider, filters, IPv4 preference, censorship protection): a lock on the path makes
    // every setting below it read-only (`LockMode::Subtree`), and the backend refuses the DNS
    // commands (rollout_admin::require_backend_call_allowed). The URL is reported, not stored.
    text(
        "ForceSecureDNS",
        true,
        &[Effect::Set {
            path: DNS_SETTINGS_PATH,
            value: Forced::FromPolicy,
        }],
    ),
    flag(
        "DisableSelfDestruct",
        &[set_bool("ideal.privacy.selfDestruct.enabled", false)],
    ),
    flag(
        "RequireStartupPin",
        &[set_bool("ideal.privacy.startupPin.enabled", true)],
    ),
    text("ManagedBannerText", true, &[]),
    flag("HideLockdown", &[require(HIDDEN_ACTIONS_PATH, &["lockdown"])]),
    flag("HideShred", &[require(HIDDEN_ACTIONS_PATH, &["delete"])]),
    flag("HideTraceWipes", &[require(HIDDEN_ACTIONS_PATH, &["scrubMeta"])]),
    flag("AdminModeAllowed", &[]),
    PolicyDef {
        name: "AdminModeIdleMinutes",
        kind: Kind::Count { min: 1, max: 60 },
        fleet_settable: true,
        effects: &[],
    },
    text("UpdateSharePath", false, &[]),
    text("FleetServerUrl", false, &[]),
    PolicyDef {
        name: "EnableMachineMode",
        kind: Kind::Flag,
        fleet_settable: false,
        effects: &[],
    },
    // ── Lane 3 additions ────────────────────────────────────────────────────
    flag("ForceCasualPersona", &[set_str("app.persona", "casual")]),
    // density wins when set; experienceLevel is the legacy fallback it reads.
    flag(
        "ForceGuidedInterface",
        &[
            set_str("app.density", "guided"),
            set_str("app.experienceLevel", "simple"),
        ],
    ),
    flag(
        "SkipFirstRunTour",
        &[
            set_bool("app.hasSeenMandatoryTour", true),
            set_bool("app.hideTour", true),
        ],
    ),
    flag(
        "UpdatesManagedByIT",
        &[
            set_bool("app.disableUpdates", true),
            set_bool("app.autoUpdate", false),
        ],
    ),
    flag(
        "HideSavedSitesPanel",
        &[require(HIDDEN_PANELS_PATH, &["server-apps"])],
    ),
    flag("HideFlowsPanel", &[require(HIDDEN_PANELS_PATH, &["flows"])]),
    flag(
        "HideProductivityPanel",
        &[require(HIDDEN_PANELS_PATH, &["productivity"])],
    ),
    flag(
        "FixAllExcludeServiceProfile",
        &[require(FIX_ALL_EXCLUSIONS_PATH, &["services-profile"])],
    ),
    flag(
        "FixAllExcludeClipboardHistory",
        &[require(
            FIX_ALL_EXCLUSIONS_PATH,
            &["clipboardHistory", "drift:clipboardHistory"],
        )],
    ),
    flag(
        "FixAllExcludeClipboardSync",
        &[require(
            FIX_ALL_EXCLUSIONS_PATH,
            &["cloudClipboard", "drift:cloudClipboard"],
        )],
    ),
    // Read by the screens and the report (gpo_policy::pages), like the one-page flags; no settings path.
    text("HiddenPages", true, &[]),
    // Hosts blocklist ids; applied by the SYSTEM service (wincmd-netpolicy), shown on and locked in the Network panel.
    text("EnforcedBlocklists", true, &[]),
    // Firewall port-block preset ids; applied by the SYSTEM service (wincmd-netpolicy).
    text("EnforcedPortBlocks", true, &[]),
    flag(
        "EnforceWifiGuard",
        &[Effect::Set {
            path: WIFI_GUARD_ENABLED_PATH,
            value: Forced::Bool(true),
        }],
    ),
];

pub fn find_policy(name: &str) -> Option<&'static PolicyDef> {
    POLICIES.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// A setting path from the LockedSettings list must look like a dot-path.
pub fn is_valid_setting_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 128
        && path
            .split('.')
            .all(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
}

/// True when `lock` equals `query` or is an ancestor of it, segment-aware
/// ("app.persona" does not cover "app.personaX").
pub fn path_covers(lock: &str, query: &str) -> bool {
    query == lock || (query.len() > lock.len() && query.starts_with(lock) && query.as_bytes()[lock.len()] == b'.')
}
