// flow_probe.rs — reads the machine state behind Flow conditions: battery level,
// the joined Wi-Fi network and the USB devices that are plugged in.
//
// Every reading is "known" or "unavailable"; nothing here guesses. Anything
// that could make a reading wrong (an unparseable table, a name Windows
// returned in a code page we cannot decode, several adapters that disagree)
// is reported as unavailable so the caller holds the dependent flows back
// instead of evaluating them against a misleading value.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::flow_world::{Reading, UsbPresent, WorldInputs, WorldNeeds};

const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// Events that arrive together share one probe; anything older is re-read.
const CACHE_TTL: Duration = Duration::from_secs(1);

/// `GetSystemPowerStatus` fields to a percentage: `None` when there is no
/// system battery or the level is unknown.
pub fn battery_percent_from_status(battery_flag: u8, life_percent: u8) -> Option<u32> {
    const NO_SYSTEM_BATTERY: u8 = 128;
    const UNKNOWN_STATUS: u8 = 255;
    if battery_flag == UNKNOWN_STATUS || battery_flag & NO_SYSTEM_BATTERY != 0 || life_percent > 100
    {
        None
    } else {
        Some(u32::from(life_percent))
    }
}

/// Parse `netsh wlan show interfaces`. `Some(Some(ssid))` when associated,
/// `Some(None)` when the interface table printed but no network is joined,
/// `None` (unknown) when the output is not an interface table, a name is not
/// plain ASCII (netsh writes the OEM code page, which cannot be decoded or
/// compared reliably), several adapters report different networks, or an
/// adapter shows an access point (BSSID) but no network name.
pub fn parse_netsh_ssid(stdout: &str) -> Option<Option<String>> {
    let mut table_rows = 0;
    let mut ssids: Vec<String> = Vec::new();
    let mut access_point_rows = 0;
    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((key, value)) = trimmed
            .split_once(" : ")
            .or_else(|| trimmed.split_once(": "))
        else {
            continue;
        };
        table_rows += 1;
        let value = value.trim();
        if key.trim().eq_ignore_ascii_case("ssid") && !value.is_empty() {
            ssids.push(value.to_string());
        } else if key.trim().eq_ignore_ascii_case("bssid") && !value.is_empty() {
            access_point_rows += 1;
        }
    }
    if ssids.iter().any(|s| !s.is_ascii() || s.contains('?')) {
        return None;
    }
    ssids.sort();
    ssids.dedup();
    match ssids.len() {
        0 => (table_rows >= 3 && access_point_rows == 0).then_some(None),
        1 => Some(ssids.pop()),
        _ => None,
    }
}

/// Present USB devices from the `ConvertTo-Json` value of the probe script (an
/// array, or a bare object).
pub fn usb_present_from_pnp(value: &Value) -> Option<Vec<UsbPresent>> {
    let text = |device: &Value, key: &str| {
        device
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let entry = |device: &Value| UsbPresent {
        instance_id: text(device, "InstanceId"),
        name: text(device, "FriendlyName"),
    };
    match value {
        Value::Array(items) => Some(items.iter().map(entry).collect()),
        Value::Object(_) => Some(vec![entry(value)]),
        _ => None,
    }
}

/// Whether a cached reading can answer a request. It must have STARTED after
/// the request was made (so it cannot predate the event being evaluated), be
/// younger than the share window, and hold every input wanted.
pub fn cache_covers(
    started: Instant,
    asked: Instant,
    now: Instant,
    cached: WorldNeeds,
    wanted: WorldNeeds,
) -> bool {
    started >= asked
        && now.saturating_duration_since(started) < CACHE_TTL
        && (!wanted.battery || cached.battery)
        && (!wanted.ssid || cached.ssid)
        && (!wanted.usb || cached.usb)
}

fn system_exe(relative: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(relative)
}

/// Run a fixed command and return its raw stdout; the child is killed if the
/// timeout drops the future.
async fn run_for_stdout(exe: &str, args: &[&str]) -> Option<Vec<u8>> {
    let probe = tokio::process::Command::new(system_exe(exe))
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(PROBE_TIMEOUT, probe).await {
        Ok(Ok(out)) if out.status.success() => Some(out.stdout),
        _ => None,
    }
}

#[cfg(windows)]
fn read_battery() -> Reading<Option<u32>> {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: GetSystemPowerStatus only writes into the struct it is handed.
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Reading::Unavailable;
    }
    Reading::Known(battery_percent_from_status(
        status.BatteryFlag,
        status.BatteryLifePercent,
    ))
}

#[cfg(not(windows))]
fn read_battery() -> Reading<Option<u32>> {
    Reading::Unavailable
}

async fn read_ssid() -> Reading<Option<String>> {
    run_for_stdout("netsh.exe", &["wlan", "show", "interfaces"])
        .await
        .and_then(|stdout| parse_netsh_ssid(&String::from_utf8_lossy(&stdout)))
        .map_or(Reading::Unavailable, Reading::Known)
}

// Every present device on the USB bus, with no class or status filter, so a
// phone, camera, serial adapter or device in a problem state still counts as
// plugged in (only the hub controllers themselves are left out). `-InputObject`
// keeps zero or one result an array, and the output is forced to UTF-8 so a
// non-ASCII device name survives intact (it is decoded strictly).
const USB_PRESENT_SCRIPT: &str = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; ConvertTo-Json -Compress -InputObject @(Get-PnpDevice -PresentOnly | Where-Object { $_.InstanceId -like 'USB\\*' -or $_.InstanceId -like 'USBSTOR\\*' } | Where-Object { $_.InstanceId -notlike 'USB\\ROOT_HUB*' } | Select-Object InstanceId, FriendlyName)";

async fn read_usb() -> Reading<Vec<UsbPresent>> {
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        USB_PRESENT_SCRIPT,
    ];
    run_for_stdout("WindowsPowerShell\\v1.0\\powershell.exe", &args)
        .await
        .and_then(|stdout| String::from_utf8(stdout).ok())
        .and_then(|text| {
            serde_json::from_str::<Value>(text.trim().trim_start_matches('\u{feff}')).ok()
        })
        .and_then(|value| usb_present_from_pnp(&value))
        .map_or(Reading::Unavailable, Reading::Known)
}

async fn read_inputs(needs: WorldNeeds) -> WorldInputs {
    let (ssid, usb) = tokio::join!(async { needs.ssid.then_some(read_ssid().await) }, async {
        needs.usb.then_some(read_usb().await)
    },);
    WorldInputs {
        battery_percent: if needs.battery {
            read_battery()
        } else {
            Reading::NotNeeded
        },
        ssid: ssid.unwrap_or(Reading::NotNeeded),
        usb: usb.unwrap_or(Reading::NotNeeded),
    }
}

struct Cached {
    started: Instant,
    needs: WorldNeeds,
    inputs: WorldInputs,
}

// Held while probing so concurrent events wait for one reading instead of each
// spawning their own.
static CACHE: tokio::sync::Mutex<Option<Cached>> = tokio::sync::Mutex::const_new(None);

/// Probe exactly the inputs in `needs`. `fresh` skips the one-second share of
/// a reading made for a concurrent event (a manual run wants the current state).
pub async fn read_world_inputs(needs: WorldNeeds, fresh: bool) -> WorldInputs {
    if needs == WorldNeeds::default() {
        return WorldInputs::default();
    }
    let asked = Instant::now();
    let mut cache = CACHE.lock().await;
    if let Some(hit) = cache
        .as_ref()
        .filter(|c| !fresh && cache_covers(c.started, asked, Instant::now(), c.needs, needs))
    {
        return hit.inputs.clone();
    }
    let started = Instant::now();
    let inputs = read_inputs(needs).await;
    *cache = Some(Cached {
        started,
        needs,
        inputs: inputs.clone(),
    });
    inputs
}

#[cfg(test)]
mod tests;
