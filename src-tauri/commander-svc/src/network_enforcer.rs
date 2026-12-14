// SPDX-License-Identifier: AGPL-3.0-or-later
//! Applies admin Network Control policy (`EnforcedBlocklists`, `EnforcedPortBlocks`) from the SYSTEM
//! service, with nobody signed in. The rules live in `wincmd-netpolicy`; this file only reads the
//! registry, takes the hosts-file mutex the Network panel also uses, runs the fixed `netsh` calls,
//! and reports what happened.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use wincmd_netpolicy::enforce::{run_hosts, HostsStatus, PolicyReads};
use wincmd_netpolicy::fw_enforce::{run_firewall, FirewallStatus, Netsh};
use wincmd_netpolicy::policy::Lookup;
use wincmd_netpolicy::protect::{host_of, port_of, Protected};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_SZ, RRF_NOEXPAND, RRF_RT_ANY, RRF_SUBKEY_WOW6464KEY};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

const GROUP_KEY: &str = r"SOFTWARE\Policies\ServaLabs\WinCommander";
const FLEET_KEY: &str = r"SOFTWARE\ServaLabs\WinCommander\FleetPolicy";
const TCPIP_KEY: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters";
const HOSTS_MUTEX: &str = r"Global\WinCommander_HostsFile";
const STATUS_FILE: &str = "network-enforcer-status.json";
const TICK: Duration = Duration::from_secs(60);
const STATUS_REFRESH: Duration = Duration::from_secs(15 * 60);
const FIREWALL_RECHECK: Duration = Duration::from_secs(15 * 60);
const MAX_VALUE_BYTES: u32 = 64 * 1024;
const MAX_CONFIG_BYTES: u64 = 16 * 1024;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn read_string(subkey: &str, name: &str) -> Lookup {
    const NOT_FOUND: [u32; 2] = [2, 3];
    let (subkey, name) = (wide(subkey), wide(name));
    let flags = RRF_RT_ANY | RRF_NOEXPAND | RRF_SUBKEY_WOW6464KEY;
    let (mut kind, mut size) = (0u32, 0u32);
    // SAFETY: both strings are NUL-terminated; a null data pointer asks only for the type and size.
    let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), name.as_ptr(), flags, &mut kind, std::ptr::null_mut(), &mut size) };
    if NOT_FOUND.contains(&status) {
        return Lookup::NotSet;
    }
    if status != 0 {
        return Lookup::Unreadable;
    }
    if (kind != REG_SZ && kind != REG_EXPAND_SZ) || size > MAX_VALUE_BYTES {
        return Lookup::WrongType;
    }
    let mut buffer = vec![0u16; (size as usize) / 2 + 1];
    let mut capacity = (buffer.len() * 2) as u32;
    // SAFETY: `buffer` holds `capacity` writable bytes.
    let status = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), name.as_ptr(), flags, &mut kind, buffer.as_mut_ptr().cast(), &mut capacity) };
    if status != 0 {
        return Lookup::Unreadable;
    }
    let length = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Lookup::Text(String::from_utf16_lossy(&buffer[..length]))
}

struct RegistryReads;

impl PolicyReads for RegistryReads {
    fn read(&self, name: &str) -> (Lookup, Lookup) {
        (read_string(GROUP_KEY, name), read_string(FLEET_KEY, name))
    }
}

fn dns_domain() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsDomain, GetComputerNameExW};
    let mut buffer = vec![0u16; 512];
    let mut size = buffer.len() as u32;
    // SAFETY: `buffer` holds `size` writable UTF-16 units.
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsDomain, buffer.as_mut_ptr(), &mut size) };
    (ok != 0 && size > 0).then(|| String::from_utf16_lossy(&buffer[..size as usize]))
}

/// Fleet server URLs this PC knows: the Group Policy value and any URL in the machine agent's configuration.
fn fleet_urls() -> Vec<String> {
    let mut urls = Vec::new();
    if let Lookup::Text(url) = read_string(GROUP_KEY, "FleetServerUrl") {
        urls.push(url);
    }
    let config = crate::system_paths::program_data_dir().ok().map(|dir| dir.join("WinCommander").join("fleet-machine").join("config.json"));
    let bytes = config.filter(|p| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_CONFIG_BYTES)).and_then(|p| std::fs::read(p).ok());
    urls.extend(bytes.and_then(|b| server_url_in(&b)));
    urls
}

/// Only the machine agent's `serverUrl`: no other string in the file may add a protected host or port,
/// so a stray or planted value cannot exempt a name from enforcement.
fn server_url_in(config: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(config).ok()?;
    value.get("serverUrl")?.as_str().filter(|s| s.starts_with("http")).map(str::to_string)
}

/// Names the policy must never black-hole on this PC: the AD domain and DNS search suffixes, and the Fleet server.
fn protected_here(urls: &[String]) -> Protected {
    let mut names: Vec<String> = dns_domain().into_iter().collect();
    for value in ["Domain", "NV Domain", "SearchList"] {
        if let Lookup::Text(text) = read_string(TCPIP_KEY, value) {
            names.extend(text.split([',', ' ']).map(str::to_string));
        }
    }
    names.extend(urls.iter().filter_map(|u| host_of(u)));
    Protected::new(names)
}

struct HostsMutex(windows_sys::Win32::Foundation::HANDLE);

impl HostsMutex {
    fn take(timeout: Duration) -> Option<Self> {
        let name = wide(HOSTS_MUTEX);
        // SAFETY: a null security descriptor means the default; the name is NUL-terminated.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is a live mutex handle.
        match unsafe { WaitForSingleObject(handle, timeout.as_millis() as u32) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Self(handle)),
            _ => {
                // SAFETY: closing the handle opened above.
                unsafe { CloseHandle(handle) };
                None
            }
        }
    }
}

impl Drop for HostsMutex {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex and the handle.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

fn hosts_path() -> Option<PathBuf> {
    Some(crate::system_paths::system_directory().ok()?.join("drivers").join("etc").join("hosts"))
}

fn run_system_tool(tool: &str, args: &[String]) -> bool {
    let Ok(dir) = crate::system_paths::system_directory() else { return false };
    std::process::Command::new(dir.join(tool)).args(args).output().is_ok_and(|o| o.status.success())
}

struct RealNetsh;

impl Netsh for RealNetsh {
    fn run(&self, args: &[String]) -> bool {
        run_system_tool("netsh.exe", args)
    }
}

/// One hosts pass. `None` means it could not start (no hosts path, or the file is busy); nothing changed.
fn hosts_pass(urls: &[String]) -> Option<HostsStatus> {
    let path = hosts_path()?;
    let _lock = HostsMutex::take(Duration::from_secs(5))?;
    let status = run_hosts(&RegistryReads, &protected_here(urls), &path);
    if status.result == "applied" || status.result == "removed" {
        run_system_tool("ipconfig.exe", &["/flushdns".to_string()]);
    }
    Some(status)
}

fn write_status(hosts: Option<&HostsStatus>, firewall: Option<&FirewallStatus>) {
    let Ok(base) = crate::system_paths::program_data_dir() else { return };
    let dir = base.join("WinCommander");
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let document = serde_json::json!({ "schema": 1, "checkedAtUnix": unix, "hosts": hosts, "firewall": firewall, "note": "Written by the WinCommander service for wincommander-free.exe --policy-report; informational only." });
    // A fresh name opened with create_new: a file or link planted at a guessable name is never written through.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let (file, temp) = (dir.join(STATUS_FILE), dir.join(format!("{STATUS_FILE}.{}-{nanos}.tmp", std::process::id())));
    let written = std::fs::create_dir_all(&dir).is_ok()
        && std::fs::OpenOptions::new().write(true).create_new(true).open(&temp).and_then(|mut f| std::io::Write::write_all(&mut f, document.to_string().as_bytes())).is_ok();
    if written && std::fs::rename(&temp, &file).is_err() || !written {
        let _ = std::fs::remove_file(&temp);
    }
}

#[derive(Default)]
struct State {
    hosts_signature: String,
    firewall_signature: String,
    firewall_applied: Option<String>,
    firewall_checked: Option<Instant>,
    last_detail: String,
    last_written: Option<Instant>,
}

/// One tick of both passes; returns the two statuses (each `None` when it could not run).
fn tick(state: &mut State) -> (Option<HostsStatus>, Option<FirewallStatus>) {
    let urls = fleet_urls();
    let hosts = std::panic::catch_unwind(|| hosts_pass(&urls)).ok().flatten();
    let ports: Vec<u16> = urls.iter().filter_map(|u| port_of(u)).collect();
    let force = state.firewall_checked.is_some_and(|at| at.elapsed() > FIREWALL_RECHECK);
    let firewall = std::panic::catch_unwind(|| run_firewall(&RegistryReads, &ports, &RealNetsh, state.firewall_applied.as_deref(), force)).ok();
    if let Some(fw) = &firewall {
        if fw.result != "policy_unreadable" && fw.applied_signature.is_some() {
            state.firewall_applied = fw.applied_signature.clone();
        }
        if state.firewall_checked.is_none() || force {
            state.firewall_checked = Some(Instant::now());
        }
    }
    (hosts, firewall)
}

fn report(state: &mut State, hosts: Option<&HostsStatus>, firewall: Option<&FirewallStatus>) {
    if let Some(h) = hosts.filter(|h| h.signature() != state.hosts_signature) {
        eprintln!("[wincommander-svc] network policy (hosts): {} ({} names, {} refused as protected, unknown ids {:?})", h.result, h.hosts_written, h.refused_protected, h.unknown_ids);
        state.hosts_signature = h.signature();
    }
    if let Some(f) = firewall.filter(|f| f.signature() != state.firewall_signature) {
        eprintln!("[wincommander-svc] network policy (firewall): {} (presets {:?}, refused {:?}, failed adds {})", f.result, f.enforced_ids, f.refused_never_block, f.failed_adds);
        state.firewall_signature = f.signature();
    }
    let detail = serde_json::json!({ "hosts": hosts, "firewall": firewall }).to_string();
    if detail != state.last_detail || state.last_written.is_none_or(|at| at.elapsed() > STATUS_REFRESH) {
        write_status(hosts, firewall);
        (state.last_detail, state.last_written) = (detail, Some(Instant::now()));
    }
}

/// Runs for the life of the service: once at start, then every minute, so a policy refresh or an
/// edit of the hosts file is put right within about a minute. A failed or panicking pass never stops it.
pub(crate) async fn run() {
    let mut state = State::default();
    loop {
        let outcome = tokio::task::spawn_blocking(move || {
            let result = tick(&mut state);
            (state, result)
        })
        .await;
        match outcome {
            Ok((next, (hosts, firewall))) => {
                state = next;
                report(&mut state, hosts.as_ref(), firewall.as_ref());
            }
            Err(_) => {
                eprintln!("[wincommander-svc] network policy: pass failed, continuing");
                state = State::default();
            }
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_value_or_key_reads_as_not_set_and_an_existing_string_as_text() {
        assert_eq!(read_string(GROUP_KEY, "ValueThatDoesNotExist"), Lookup::NotSet);
        assert_eq!(read_string(r"SOFTWARE\ServaLabs\NoSuchKeyForTests", "x"), Lookup::NotSet);
        assert!(matches!(read_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "ProductName"), Lookup::Text(t) if !t.is_empty()));
        assert_eq!(read_string(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "InstallDate"), Lookup::WrongType);
    }

    #[test]
    fn this_pcs_protected_names_always_include_the_built_ins_and_the_fleet_host() {
        let protected = protected_here(&["https://fleet.corp.example:8787".to_string()]);
        assert!(protected.is_protected("localhost") && protected.is_protected("download.windowsupdate.com") && protected.is_protected("fleet.corp.example"));
        assert!(!protected.is_protected("www.facebook.com"));
    }

    #[test]
    fn only_the_server_url_key_of_the_agent_config_counts() {
        let config = br#"{"version":1,"serverUrl":"https://fleet.corp.example:8787","deviceId":"https://facebook.com","meshEndpoints":["http://h:23"]}"#;
        assert_eq!(server_url_in(config).as_deref(), Some("https://fleet.corp.example:8787"));
        assert_eq!(server_url_in(br#"{"x":"https://facebook.com"}"#), None);
        assert_eq!(server_url_in(b"not json"), None);
        assert_eq!(server_url_in(br#"{"serverUrl":"ftp://x"}"#), None);
    }

    #[test]
    fn the_hosts_path_is_the_real_drivers_etc_file() {
        assert!(hosts_path().unwrap().ends_with(r"drivers\etc\hosts"));
    }

    #[test]
    fn the_real_netsh_runner_reports_failure_for_an_unknown_rule_and_success_for_a_read() {
        assert!(!RealNetsh.run(&["advfirewall".into(), "firewall".into(), "show".into(), "rule".into(), "name=WINCOMMANDER_POLICY_NO_SUCH_RULE_FOR_TESTS".into()]));
        assert!(RealNetsh.run(&["advfirewall".into(), "show".into(), "currentprofile".into(), "state".into()]));
    }
}
