// SPDX-License-Identifier: AGPL-3.0-or-later
//! Removes the app at the end of a lockdown: a detached PowerShell host that outlives it.
//!
//! The script destroys data and can shut the PC down. Tests parse it and never run it.
//! It takes every path and host name from `WC_*` environment variables, so nothing
//! from this PC is spliced into PowerShell source.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Child, Stdio};

const SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
# Tells the app this host compiled the script and began it; the app waits for that.
[void]([Threading.EventWaitHandle]::OpenExisting($env:WC_STARTED_EVENT).Set())
$system32 = [Environment]::SystemDirectory
# Modules load from System32 only: this may run elevated, and the default path starts in Documents.
$env:PSModulePath = "$system32\WindowsPowerShell\v1.0\Modules"

# The app is usually gone before this runs, so its process id may already belong to
# something else: only a process with the app's own file name is waited for or killed.
$appProcess = Get-Process -Id ([int]$env:WC_APP_PID)
if ($appProcess -and [IO.Path]::GetFileName($appProcess.Path) -eq [IO.Path]::GetFileName($env:WC_APP_EXE) -and -not $appProcess.WaitForExit(10000)) {
    $appProcess.Kill()
    [void]$appProcess.WaitForExit(5000)
}

# Standalone, because the app modules are about to be deleted. It never follows
# a junction or symbolic link, so it cannot leave the folder it was given.
function Remove-WcData {
    param([string]$Path, [switch]$NoOverwrite)
    # Cleared first: a failed lookup must not leave the caller's folder in scope.
    $item = $null
    $stream = $null
    $item = Get-Item -LiteralPath $Path -Force
    if (-not $item) { return }
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        $item.Delete()
        return
    }
    # A hard link shares content and attributes with a file elsewhere: only the name goes.
    if ($item.LinkType -ne 'HardLink') { $item.Attributes = 'Normal' }
    if ($item.PSIsContainer) {
        foreach ($child in @(Get-ChildItem -LiteralPath $Path -Force)) { Remove-WcData -Path $child.FullName -NoOverwrite:$NoOverwrite }
    } elseif (-not $NoOverwrite -and $item.LinkType -ne 'HardLink') {
        try {
            $stream = [IO.File]::Open($Path, 'Open', 'Write', 'None')
            $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
            $buffer = New-Object byte[] 65536
            $length = $stream.Length
            for ($pass = 0; $pass -lt 7; $pass++) {
                $stream.Position = 0
                $written = [long]0
                while ($written -lt $length) {
                    $chunk = [int][Math]::Min([long]$buffer.Length, $length - $written)
                    $rng.GetBytes($buffer)
                    $stream.Write($buffer, 0, $chunk)
                    $written += $chunk
                }
                $stream.Flush()
            }
            $stream.Dispose()
        } catch { if ($stream) { $stream.Dispose() } }
    }
    # Not recursive, and not renamed: a folder that still holds something stays
    # where the second pass will find it.
    if ($item.PSIsContainer) { [IO.Directory]::Delete($Path, $false); return }
    $target = $Path
    $anonymous = [IO.Path]::Combine([IO.Path]::GetDirectoryName($Path), [Guid]::NewGuid().ToString())
    Rename-Item -LiteralPath $Path -NewName ([IO.Path]::GetFileName($anonymous)) -Force
    if (Test-Path -LiteralPath $anonymous) { $target = $anonymous }
    [IO.File]::Delete($target)
}

# ProgramData holds the licence cache, PIN hashes, encrypted settings and the Pro sidecar.
$dataDirs = @($env:WC_DATA_DIRS -split '\|' | Where-Object {
    $_ -match '^[A-Za-z]:\\' -and [IO.Path]::GetFileName($_) -in @('WinCommander', 'com.servalabs.wincommander')
})
foreach ($dataDir in $dataDirs) { Remove-WcData -Path $dataDir }

# WinCommander's own service holds files open and would outlive the app. The data
# goes first so that a slow stop never delays it; a second pass takes the rest.
& "$system32\sc.exe" stop WinCommanderSvc | Out-Null
if ($LASTEXITCODE -eq 0) { (Get-Service -Name WinCommanderSvc).WaitForStatus('Stopped', [TimeSpan]::FromSeconds(30)) }
& "$system32\sc.exe" delete WinCommanderSvc | Out-Null
# WebView2 helper processes can hold files for a moment after the app exits.
for ($attempt = 0; $attempt -lt 5; $attempt++) {
    foreach ($dataDir in $dataDirs) { Remove-WcData -Path $dataDir }
    if (-not @($dataDirs | Where-Object { Test-Path -LiteralPath $_ })) { break }
    Start-Sleep -Seconds 2
}

# Erase registry footprint (HKCU)
# Context menu entries: use reg.exe because PowerShell's Remove-Item treats the
# literal '*' in the key path as a wildcard and silently fails to find the key.
& "$system32\reg.exe" delete "HKCU\Software\Classes\*\shell\WinCommanderShred" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\shell\WinCommanderShred" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\AllFilesystemObjects\shell\WinCommanderShred" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\Background\shell\WinCommanderShred" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\*\shell\WinCommanderScrub" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\shell\WinCommanderScrub" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\AllFilesystemObjects\shell\WinCommanderScrub" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\*\shell\WinCommanderSafeCopy" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\shell\WinCommanderSafeCopy" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\AllFilesystemObjects\shell\WinCommanderSafeCopy" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\shell\WinCommanderSafePaste" /f 2>$null
& "$system32\reg.exe" delete "HKCU\Software\Classes\Directory\Background\shell\WinCommanderSafePaste" /f 2>$null
Remove-Item -Path 'HKCU:\Software\WinCommander' -Recurse -Force
Remove-Item -Path 'HKCU:\Software\com.servalabs.wincommander' -Recurse -Force
Remove-Item -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WinCommander' -Recurse -Force
# Protocol handlers
Get-ChildItem 'HKCU:\Software\Classes' | Where-Object { $_.Name -like '*WinCommander*' } | Remove-Item -Recurse -Force
# Erase registry footprint (HKLM: needs administrator, fails silently otherwise)
Remove-Item -Path 'HKLM:\Software\WinCommander' -Recurse -Force
Remove-Item -Path 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\WinCommander' -Recurse -Force

# Remove scheduled tasks created by the app. The older generic names are names
# other software may use too, so they go only when the task starts WinCommander.
$genericTaskNames = @('System Update Service', 'Sys Health Checker', 'SM-AS', 'SM-EL', 'SL-AS', 'SL-EL')
Get-ScheduledTask | Where-Object {
    $_.TaskName -like '*WinCommander*' -or
    ($_.TaskName -in $genericTaskNames -and "$($_.Actions.Execute) $($_.Actions.Arguments)" -like '*wincommander*') -or
    $_.TaskName -like 'System_AutoErase_*' -or $_.TaskName -like 'System_SSDSanitize_*' -or $_.TaskName -like 'System_BtGet_*'
} | Unregister-ScheduledTask -Confirm:$false

# Remove firewall rules created by the app
Get-NetFirewallRule | Where-Object { $_.DisplayName -in @('WC-LockRDP', 'WC-LockRDP-Fleet', 'WC-RDP-Lock') -or $_.DisplayName -like '*WinCommander*' } | Remove-NetFirewallRule

# Only the RDP logins of hosts saved in the app. Other stored credentials are the user's.
foreach ($rdpHost in @($env:WC_RDP_HOSTS -split '\|' | Where-Object { $_ })) {
    & "$system32\cmdkey.exe" "/delete:TERMSRV/$rdpHost" 2>&1 | Out-Null
}

# What the app was installed or started from. No script file is written for this:
# an elevated script in a temp folder could be rewritten before it ran.
# Local disks only: an exe on a mapped share may be the copy other PCs run.
if ($env:WC_REMOVE -match '^[A-Za-z]:\\' -and [IO.DriveInfo]::new([IO.Path]::GetPathRoot($env:WC_REMOVE)).DriveType -in @('Fixed', 'Removable')) {
    Remove-WcData -Path $env:WC_REMOVE -NoOverwrite
}
if ($env:WC_SHUTDOWN -eq '1') { & "$system32\shutdown.exe" /s /t 5 }
"#;

/// Windows known folders. The matching environment variables are caller-controlled
/// and must not choose what an elevated process deletes.
#[derive(Default)]
struct Folders {
    program_data: Option<PathBuf>,
    roaming_app_data: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    program_files: Option<PathBuf>,
    program_files_x86: Option<PathBuf>,
}

impl Folders {
    #[cfg(windows)]
    fn of_this_pc() -> Result<Self, String> {
        use crate::paths::known_folder;
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
            FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData,
        };
        Ok(Self {
            program_data: known_folder(&FOLDERID_ProgramData),
            roaming_app_data: known_folder(&FOLDERID_RoamingAppData),
            local_app_data: known_folder(&FOLDERID_LocalAppData),
            program_files: known_folder(&FOLDERID_ProgramFiles),
            program_files_x86: known_folder(&FOLDERID_ProgramFilesX86),
        })
    }

    #[cfg(not(windows))]
    fn of_this_pc() -> Result<Self, String> {
        Err("Lockdown app removal is only supported on Windows".to_string())
    }

    /// The only folders whose whole content is erased.
    fn data_dirs(&self) -> Vec<PathBuf> {
        under(&[
            (&self.program_data, "WinCommander"),
            (&self.roaming_app_data, "WinCommander"),
            (&self.local_app_data, "WinCommander"),
            (&self.local_app_data, "com.servalabs.wincommander"),
            (&self.local_app_data, r"Programs\WinCommander"),
        ])
    }

    /// Whether `exe_dir` is a folder that belongs to WinCommander alone. A portable
    /// or copied exe can sit in Downloads or at a drive root, and a custom install
    /// folder can be shared, so no other folder is ever removed.
    fn is_install_dir(&self, exe_dir: &Path) -> bool {
        let folded = |path: &Path| path.to_string_lossy().trim_end_matches('\\').to_lowercase();
        under(&[
            (&self.program_files, "WinCommander"),
            (&self.program_files_x86, "WinCommander"),
            (&self.local_app_data, "WinCommander"),
            (&self.local_app_data, r"Programs\WinCommander"),
        ])
        .iter()
        .any(|dir| folded(dir) == folded(exe_dir))
    }
}

/// `base\name` for each base that resolved to a full path; never a bare or empty join.
fn under(folders: &[(&Option<PathBuf>, &str)]) -> Vec<PathBuf> {
    folders
        .iter()
        .filter_map(|(base, name)| {
            let base = base.as_ref()?;
            base.is_absolute().then(|| base.join(name))
        })
        .collect()
}

/// Saved RDP hosts that are safe to name in a `cmdkey /delete` argument.
pub(super) fn credential_hosts(nodes: &[crate::settings::RdpNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|node| node.hostname.trim().to_string())
        .filter(|host| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_alphanumeric() || ".-_:[]".contains(c))
        })
        .collect()
}

pub(super) struct Removal {
    pub app_pid: u32,
    pub exe: PathBuf,
    pub rdp_hosts: Vec<String>,
    pub shutdown: bool,
}

/// What is left of the app after its data: its own folder, else only its exe.
/// `is_local` says whether a path is on a fixed or removable drive; a share may
/// hold the one copy other PCs run.
fn leftover(exe: &Path, folders: &Folders, is_local: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    match exe.parent() {
        Some(dir) if folders.is_install_dir(dir) => Some(dir.to_path_buf()),
        _ => is_local(exe).then(|| exe.to_path_buf()),
    }
}

/// A fixed or removable drive named by letter, not a share, network drive or optical disc.
fn is_local_disk(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        let root: Vec<u16> = [letter.to_ascii_uppercase(), b':', b'\\', 0]
            .iter()
            .map(|&unit| u16::from(unit))
            .collect();
        // SAFETY: `root` is NUL-terminated and outlives the call.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        kind == DRIVE_REMOVABLE || kind == DRIVE_FIXED
    }
    #[cfg(not(windows))]
    {
        let _ = letter;
        false
    }
}

/// Every variable the script reads, always set, so an inherited one cannot steer it.
fn environment(removal: &Removal, folders: &Folders) -> [(&'static str, OsString); 7] {
    let data_dirs: Vec<OsString> = folders.data_dirs().into_iter().map(Into::into).collect();
    let remove = leftover(&removal.exe, folders, is_local_disk).unwrap_or_default();
    [
        ("WC_APP_PID", removal.app_pid.to_string().into()),
        ("WC_APP_EXE", removal.exe.clone().into()),
        ("WC_DATA_DIRS", data_dirs.join(std::ffi::OsStr::new("|"))),
        ("WC_RDP_HOSTS", removal.rdp_hosts.join("|").into()),
        ("WC_REMOVE", remove.into()),
        (
            "WC_SHUTDOWN",
            if removal.shutdown { "1" } else { "0" }.into(),
        ),
        (
            "WC_STARTED_EVENT",
            started_event_name(removal.app_pid).into(),
        ),
    ]
}

fn started_event_name(app_pid: u32) -> String {
    format!(r"Local\WinCommanderRemoval-{app_pid}")
}
/// Start `script` in a host that keeps running after this process exits. The block
/// host compiles the whole script before running any of it. A `-Command -` host
/// drops, without a word, a multi-line statement that no blank line closes.
fn start(script: &str, env: &[(&str, OsString)], folder: &Path) -> Result<Child, String> {
    #[cfg(test)]
    if script == SCRIPT {
        return Err("tests must never run the removal script".to_string());
    }
    let (mut command, exe) = super::build_powershell_block_command();
    command
        .envs(env.iter().map(|(name, value)| (name, value)))
        // Nobody reads the output, and a closed pipe would fail the script's writes.
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A working directory inside the install folder would keep it from being removed.
        .current_dir(folder);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Failed to spawn PowerShell ({exe}): {e}"))?;
    let mut stdin = child.stdin.take().ok_or("PowerShell has no input pipe")?;
    let bytes = script.as_bytes().to_vec();
    // A host that never reads must not hang the caller: it is judged by the start signal.
    std::thread::spawn(move || {
        let _ = stdin.write_all(&bytes);
    });
    Ok(child)
}

/// The script sets this named event as its first act, so the app knows the host
/// compiled and began it. A host that was refused or crashed never sets it.
#[cfg(windows)]
struct StartedEvent(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl StartedEvent {
    fn create(name: &str) -> Result<Self, String> {
        use windows_sys::Win32::System::Threading::CreateEventW;
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call; no security attributes.
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr()) };
        if handle.is_null() {
            return Err("Could not create the removal start signal".to_string());
        }
        Ok(Self(handle))
    }

    fn is_set(&self) -> bool {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        // SAFETY: the handle is open for the life of `self`.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

#[cfg(windows)]
impl Drop for StartedEvent {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by `self` and closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(not(windows))]
struct StartedEvent;

#[cfg(not(windows))]
impl StartedEvent {
    fn create(_: &str) -> Result<Self, String> {
        Err("Lockdown app removal is only supported on Windows".to_string())
    }

    fn is_set(&self) -> bool {
        false
    }
}

/// Generous: a cold host plus an antimalware scan can take seconds on a busy PC.
const START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Fire and forget: the caller exits the app, and the script waits for that. If the
/// script cannot start, or the exe cannot be found, the PC still shuts down when
/// that was asked for.
pub(super) async fn launch(rdp_hosts: Vec<String>, shutdown: bool) -> Result<(), String> {
    let outcome = tauri::async_runtime::spawn_blocking(move || match std::env::current_exe() {
        Ok(exe) => launch_with(
            &Removal {
                app_pid: std::process::id(),
                exe,
                rdp_hosts,
                shutdown,
            },
            START_TIMEOUT,
            shut_down_now,
        ),
        Err(e) => {
            if shutdown {
                shut_down_now();
            }
            Err(format!("Could not get exe path: {e}"))
        }
    })
    .await;
    outcome.unwrap_or_else(|e| {
        if shutdown {
            shut_down_now();
        }
        Err(format!("Removal launcher failed: {e}"))
    })
}

fn launch_with(
    removal: &Removal,
    timeout: std::time::Duration,
    shut_down: impl FnOnce(),
) -> Result<(), String> {
    let result = (|| {
        let folders = Folders::of_this_pc()?;
        let system32 = crate::paths::system_directory()?;
        let started = StartedEvent::create(&started_event_name(removal.app_pid))?;
        let mut child = start(SCRIPT, &environment(removal, &folders), &system32)?;
        wait_for_start(&mut child, &started, timeout)
    })();
    if result.is_err() && removal.shutdown {
        shut_down();
    }
    result
}

/// Ok once the script has signalled. Err if the host exits first or stays silent
/// for `timeout`; a silent host is stopped so that Err means nothing was removed.
fn wait_for_start(
    child: &mut Child,
    started: &StartedEvent,
    timeout: std::time::Duration,
) -> Result<(), String> {
    let began = std::time::Instant::now();
    loop {
        if started.is_set() {
            return Ok(());
        }
        match child.try_wait() {
            Ok(Some(_)) if started.is_set() => return Ok(()),

            Ok(Some(status)) => {
                return Err(format!(
                    "PowerShell exited ({status}) before it began the removal script"
                ));
            }
            Ok(None) => {}
            Err(e) => return Err(format!("PowerShell could not be watched: {e}")),
        }
        if began.elapsed() >= timeout {
            let _ = child.kill();
            return Err("PowerShell did not begin the removal script in time".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// Never in a test build: a test that reached it would power the dev PC off.
#[cfg(all(windows, not(test)))]
fn shut_down_now() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(system32) = crate::paths::system_directory() {
        let _ = std::process::Command::new(system32.join("shutdown.exe"))
            .args(["/s", "/t", "5"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(any(not(windows), test))]
fn shut_down_now() {}
#[cfg(all(test, windows))]
#[path = "app_removal_tests.rs"]
mod tests;
