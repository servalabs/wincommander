// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_provision.rs
//
// LANE 2: `WinCommander --provision`, the unattended licence / update / Pro / enrolment pass for AD
// rollouts. Contract: wincommander-pro/docs/rollout/INTERFACES.md sections 3-5. No window, no
// prompt, no network call except the one licence activation. The pass itself is pure over `Env`
// (see `pass`); `real` is the only part that touches the machine.

mod handoff;
mod keyfile;
mod licence_step;
mod local_enrolment;
pub(crate) mod markers;
mod pass;
pub(crate) mod ports;
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod protected_fs;
#[cfg(windows)]
mod real;
mod stage;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(test)]
mod protected_fs_fake;
#[cfg(test)]
mod protected_fs_tests;
#[cfg(test)]
mod pass_tests;
#[cfg(test)]
mod tests;

use wincmd_rollout::{parse_provision_args, ProvisionArgs, EXIT_NOT_IMPLEMENTED, EXIT_USAGE};

const PROXY_FLAG: &str = "--proxy";

/// `--proxy <url>` comes from the AD kit and is not in the frozen flag parser, so it is taken out
/// here first. Only a plain http(s) proxy with no sign-in embedded in the URL is accepted.
fn split_proxy_flag(args: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut proxy = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if arg != PROXY_FLAG {
            rest.push(arg.clone());
            continue;
        }
        let value = it.next().filter(|v| !v.starts_with("--")).ok_or("--proxy needs a value")?;
        if proxy.replace(validate_proxy(value)?).is_some() {
            return Err("--proxy given twice".into());
        }
    }
    Ok((rest, proxy))
}

fn validate_proxy(value: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "--proxy is not a valid URL")?;
    let plain = matches!(url.scheme(), "http" | "https") && url.host_str().is_some() && url.username().is_empty() && url.password().is_none();
    if plain {
        Ok(value.to_string())
    } else {
        Err("--proxy must be http(s)://host:port without a user name or password".into())
    }
}

/// Runs one provisioning pass and returns the process exit code. A pass never panics out: any
/// failure to even start becomes a usage/not-implemented style exit, and the result file says why.
pub fn run_provision(args: &ProvisionArgs, proxy: Option<String>) -> i32 {
    #[cfg(windows)]
    {
        match real::RealEnv::new(proxy) {
            Ok(mut env) => pass::run_pass(&mut env, args),
            Err(_) => EXIT_NOT_IMPLEMENTED,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (args, proxy);
        EXIT_NOT_IMPLEMENTED
    }
}

/// `Some(exit_code)` when `args` is a `--provision` run (handled before any window or CLI starts).
pub fn run_provision_if_requested(args: &[String]) -> Option<i32> {
    if !args.iter().any(|a| a == "--provision") {
        return None;
    }
    let parsed = split_proxy_flag(args).and_then(|(rest, proxy)| Ok((parse_provision_args(&rest)?, proxy)));
    match parsed {
        Ok((Some(parsed), proxy)) => Some(run_provision(&parsed, proxy)),
        Ok((None, _)) => None,
        Err(message) => {
            eprintln!("wincommander --provision: {message}");
            // The kit reads provision-result.json after every run, so a bad command line leaves one too.
            #[cfg(windows)]
            if let Ok(mut env) = real::RealEnv::new(None) {
                pass::usage_failure(&mut env);
            }
            Some(EXIT_USAGE)
        }
    }
}
