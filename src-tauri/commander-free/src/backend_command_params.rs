// SPDX-License-Identifier: AGPL-3.0-or-later
//! Parameters that only the native side may decide. A WebView caller can name
//! these keys, so every value is overwritten (or removed) before PowerShell runs.
use std::collections::HashMap;

use crate::settings::AppSettings;

const ALL_USERS_PARAM: &str = "AllUsers";
const EXTENSION_PREFERENCES_PARAM: &str = "ExtensionPreferences";

/// Taskbar choices live in each user's HKCU. They reach other profiles and the
/// Default profile only when Fix All runs with the all-users scope.
const PER_PROFILE_COMMANDS: &[&str] = &[
    "Set-TaskbarDebloated",
    "Reset-TaskbarDebloated",
    "Enable-EndTaskOnTaskbar",
    "Disable-EndTaskOnTaskbar",
];

/// Commands that force-install browser extensions. Settings are encrypted, so
/// PowerShell receives the user's saved per-extension choices from here.
const EXTENSION_INSTALL_COMMANDS: &[&str] = &[
    "Enable-HardenBrowserByName",
    "Enable-ChromeHardening",
    "Enable-EdgeHardening",
    "Enable-BraveHardening",
    "Enable-FirefoxHardening",
    "Install-UniversalBrowserExtensions",
];

pub(super) fn is_per_profile_command(command: &str) -> bool {
    PER_PROFILE_COMMANDS.contains(&command)
}

fn remove_param(params: &mut HashMap<String, String>, name: &str) {
    params.retain(|key, _| !key.eq_ignore_ascii_case(name));
}

pub(super) fn bind_native_params(
    command: &str,
    params: &mut HashMap<String, String>,
    all_users: bool,
    read_settings: impl FnOnce() -> Result<AppSettings, String>,
) -> Result<(), String> {
    if is_per_profile_command(command) {
        remove_param(params, ALL_USERS_PARAM);
        if all_users {
            params.insert(ALL_USERS_PARAM.to_string(), "true".to_string());
        }
    }
    if EXTENSION_INSTALL_COMMANDS.contains(&command) {
        remove_param(params, EXTENSION_PREFERENCES_PARAM);
        let preferences = read_settings()
            .map_err(|error| format!("Could not read your browser extension choices: {error}"))?
            .ideal
            .privacy
            .browser_extensions
            .unwrap_or_default();
        let json = serde_json::to_string(&preferences).map_err(|error| error.to_string())?;
        params.insert(EXTENSION_PREFERENCES_PARAM.to_string(), json);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_with(extensions: Option<HashMap<String, bool>>) -> AppSettings {
        let mut settings = crate::settings::create_default_settings();
        settings.ideal.privacy.browser_extensions = extensions;
        settings
    }

    #[test]
    fn browser_hardening_receives_saved_extension_choices_not_the_callers() {
        let mut params = HashMap::from([
            ("Name".to_string(), "Microsoft Edge".to_string()),
            (
                "extensionpreferences".to_string(),
                "{\"sponsorblock\":true}".to_string(),
            ),
        ]);
        let saved = HashMap::from([("Microsoft Edge::sponsorblock".to_string(), false)]);
        bind_native_params("Enable-HardenBrowserByName", &mut params, false, || {
            Ok(settings_with(Some(saved)))
        })
        .unwrap();
        assert!(!params.contains_key("extensionpreferences"));
        let sent: HashMap<String, bool> =
            serde_json::from_str(&params[EXTENSION_PREFERENCES_PARAM]).unwrap();
        assert_eq!(sent.get("Microsoft Edge::sponsorblock"), Some(&false));
        assert_eq!(sent.len(), 1);
    }

    #[test]
    fn unsaved_extension_choices_send_an_empty_map() {
        let mut params = HashMap::new();
        bind_native_params("Enable-ChromeHardening", &mut params, false, || {
            Ok(settings_with(None))
        })
        .unwrap();
        assert_eq!(params[EXTENSION_PREFERENCES_PARAM], "{}");
    }

    #[test]
    fn unreadable_settings_stop_the_install_instead_of_installing_everything() {
        let mut params = HashMap::new();
        let error = bind_native_params("Enable-FirefoxHardening", &mut params, false, || {
            Err("locked".to_string())
        })
        .unwrap_err();
        assert!(error.contains("locked"));
        assert!(!params.contains_key(EXTENSION_PREFERENCES_PARAM));
    }

    #[test]
    fn restore_and_unrelated_commands_never_read_settings() {
        for command in ["Disable-HardenBrowserByName", "Disable-BingSearch"] {
            let mut params = HashMap::new();
            bind_native_params(command, &mut params, false, || {
                panic!("{command} must not read settings")
            })
            .unwrap();
            assert!(params.is_empty());
        }
    }

    #[test]
    fn taskbar_writes_reach_other_profiles_only_in_all_users_scope() {
        for command in PER_PROFILE_COMMANDS {
            let mut params = HashMap::from([("allusers".to_string(), "true".to_string())]);
            bind_native_params(command, &mut params, false, || unreachable!()).unwrap();
            assert!(
                params.is_empty(),
                "{command} kept a caller-supplied AllUsers"
            );

            bind_native_params(command, &mut params, true, || unreachable!()).unwrap();
            assert_eq!(
                params.get(ALL_USERS_PARAM).map(String::as_str),
                Some("true")
            );
        }
    }
}
