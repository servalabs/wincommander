// SPDX-License-Identifier: AGPL-3.0-or-later
// The removal script is destructive. These tests only read and parse it.
use super::*;
use std::time::{Duration, Instant};

fn pc() -> Folders {
    Folders {
        program_data: Some(r"C:\ProgramData".into()),
        roaming_app_data: Some(r"C:\Users\a\AppData\Roaming".into()),
        local_app_data: Some(r"C:\Users\a\AppData\Local".into()),
        program_files: Some(r"C:\Program Files".into()),
        program_files_x86: Some(r"C:\Program Files (x86)".into()),
    }
}

fn removal(exe: &str) -> Removal {
    Removal {
        app_pid: 4321,
        exe: exe.into(),
        rdp_hosts: vec![],
        shutdown: false,
    }
}

/// Parse (never run) a script and list every variable it assigns.
fn assigned_variables(script: &str) -> Vec<String> {
    const ANALYSE: &str = r#"
$ErrorActionPreference = 'Stop'
$source = [IO.File]::ReadAllText($env:WC_TEST_SCRIPT, [Text.Encoding]::UTF8)
$parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$parseErrors)
if ($parseErrors.Count) { [Console]::Error.Write(($parseErrors | Out-String)); exit 1 }
foreach ($node in $ast.FindAll({ $true }, $true)) {
    $target = $null
    if ($node -is [Management.Automation.Language.AssignmentStatementAst]) { $target = $node.Left }
    elseif ($node -is [Management.Automation.Language.ForEachStatementAst]) { $target = $node.Variable }
    elseif ($node -is [Management.Automation.Language.ParameterAst]) { $target = $node.Name }
    while ($target -is [Management.Automation.Language.AttributedExpressionAst]) { $target = $target.Child }
    foreach ($variable in @($target)) {
        if ($variable -is [Management.Automation.Language.VariableExpressionAst]) { $variable.VariablePath.UserPath }
    }
}
"#;
    let folder = tempfile::tempdir().expect("fixture folder");
    let file = folder.path().join("script.txt");
    std::fs::write(&file, script).expect("write script text");
    let (mut command, _) = super::super::build_powershell_block_command();
    let mut child = command
        .env("WC_TEST_SCRIPT", &file)
        .spawn()
        .expect("start parser host");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(ANALYSE.as_bytes())
        .unwrap();
    let output = child.wait_with_output().expect("parser host");
    assert!(
        output.status.success(),
        "script does not parse: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().to_ascii_lowercase())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Variables PowerShell owns. Writing to one fails or changes meaning; `$PID`
/// being read-only made the removal script kill itself before it erased anything.
const AUTOMATIC: &[&str] = &[
    "_",
    "args",
    "consolefilename",
    "enabledexperimentalfeatures",
    "error",
    "event",
    "eventargs",
    "eventsubscriber",
    "executioncontext",
    "false",
    "foreach",
    "home",
    "host",
    "input",
    "iscoreclr",
    "islinux",
    "ismacos",
    "iswindows",
    "lastexitcode",
    "matches",
    "myinvocation",
    "nestedpromptlevel",
    "null",
    "pid",
    "profile",
    "psboundparameters",
    "pscmdlet",
    "pscommandpath",
    "psculture",
    "psdebugcontext",
    "psedition",
    "pshome",
    "psitem",
    "psscriptroot",
    "pssenderinfo",
    "psuiculture",
    "psversiontable",
    "pwd",
    "sender",
    "shellid",
    "stacktrace",
    "switch",
    "this",
    "true",
];

#[test]
fn parser_check_reports_an_assignment_to_pid() {
    let assigned = assigned_variables("$pid = 4\nforeach ($host in 1) { $input = 2 }\n");
    assert_eq!(assigned, ["pid", "host", "input"]);
}

#[test]
fn removal_script_parses_and_assigns_no_automatic_variable() {
    let assigned = assigned_variables(&format!("if ($wcProbe) {{ return }}; {SCRIPT}"));
    assert!(
        assigned.iter().any(|name| name == "appprocess"),
        "{assigned:?}"
    );
    for name in &assigned {
        assert!(!AUTOMATIC.contains(&name.as_str()), "assigns ${name}");
    }
    // Writes the assignment walk cannot see.
    for banned in ["Set-Variable", "New-Variable", "[ref]", "Clear-Variable"] {
        assert!(!SCRIPT.contains(banned), "{banned}");
    }
}

#[test]
fn delivery_runs_a_script_whose_last_block_has_no_blank_line_after_it() {
    let folder = tempfile::tempdir().expect("fixture folder");
    let marker = folder.path().join("marker.txt");
    // Harmless, and shaped like the case `-Command -` silently skips.
    let script = "if ($env:WC_TEST_MARKER) {\n    foreach ($n in 1) {\n        \
                  [IO.File]::WriteAllText($env:WC_TEST_MARKER, 'ran')\n    }\n}";
    let env = [("WC_TEST_MARKER", marker.clone().into_os_string())];
    let mut child = start(script, &env, &pc_system32()).expect("start host");
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            panic!("marker script exceeded its deadline");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        std::fs::read_to_string(&marker).expect("marker written"),
        "ran"
    );
}

fn pc_system32() -> PathBuf {
    crate::paths::system_directory().expect("system directory")
}

#[test]
fn test_builds_refuse_to_start_the_removal_script() {
    let error = start(SCRIPT, &[], &pc_system32()).map(drop).unwrap_err();
    assert!(error.contains("never run"));
}

#[test]
fn script_reads_only_variables_that_are_always_set() {
    let set = environment(&removal(r"C:\x\WinCommander.exe"), &pc()).map(|(name, _)| name);
    for tail in SCRIPT.split("$env:").skip(1) {
        let name: String = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        // PSModulePath is the one the script sets for itself.
        let own = name == "PSModulePath";
        assert!(
            own || set.contains(&name.as_str()),
            "script reads unset $env:{name}"
        );
    }
    assert!(SCRIPT.is_ascii());
}

#[test]
fn only_wincommander_folders_are_erased() {
    let dirs = pc().data_dirs();
    assert_eq!(dirs.len(), 5);
    for dir in dirs {
        let leaf = dir.file_name().unwrap().to_str().unwrap();
        assert!(
            ["WinCommander", "com.servalabs.wincommander"].contains(&leaf),
            "{dir:?}"
        );
    }
}

#[test]
fn unresolved_or_relative_base_folders_produce_no_delete_target() {
    assert!(Folders::default().data_dirs().is_empty());
    let relative = Folders {
        program_data: Some("".into()),
        local_app_data: Some("relative".into()),
        ..Folders::default()
    };
    assert!(relative.data_dirs().is_empty());
}

#[test]
fn a_shared_folder_is_never_removed_only_the_exe_in_it() {
    for exe in [
        r"E:\WinCommander.exe",
        r"C:\Users\a\Downloads\WinCommander.exe",
        r"C:\Users\a\Desktop\tools\WinCommander.exe",
        r"C:\Users\a\WinCommander.exe",
        r"C:\Program Files\WinCommander.exe",
        r"D:\Apps\WinCommander\WinCommander.exe",
        r"C:\Users\a\AppData\Local\Programs\Other\WinCommander.exe",
    ] {
        assert_eq!(
            leftover(Path::new(exe), &pc(), |_| true),
            Some(exe.into()),
            "{exe}"
        );
    }
}

#[test]
fn a_dedicated_install_folder_is_removed() {
    let exe = Path::new(r"c:\program files\WinCommander\wincommander-free.exe");
    assert_eq!(
        leftover(exe, &pc(), |_| false),
        Some(r"c:\program files\WinCommander".into())
    );
}

#[test]
fn an_exe_that_is_not_on_a_local_disk_is_left_alone() {
    let exe = Path::new(r"Z:\Apps\WinCommander.exe");
    assert_eq!(leftover(exe, &pc(), |_| false), None);
    assert_eq!(leftover(exe, &pc(), |_| true), Some(exe.into()));
}

#[test]
fn only_fixed_and_removable_lettered_drives_count_as_local() {
    // The test PC's system drive is a fixed disk; a share has no drive letter.
    assert!(is_local_disk(Path::new(r"C:\Users\a\WinCommander.exe")));
    assert!(!is_local_disk(Path::new(
        r"\\server\share\WinCommander.exe"
    )));
    assert!(!is_local_disk(Path::new(
        r"\\?\UNC\server\share\WinCommander.exe"
    )));
    assert!(!is_local_disk(Path::new(r"relative\WinCommander.exe")));
}

#[test]
fn shutdown_is_requested_only_when_asked() {
    let mut request = removal(r"C:\x\WinCommander.exe");
    let shutdown = |r: &Removal| environment(r, &pc())[5].1.clone();
    assert_eq!(shutdown(&request), "0");
    request.shutdown = true;
    assert_eq!(shutdown(&request), "1");
}

/// An elevated script file in a user-writable folder can be rewritten before it runs.
#[test]
fn removal_script_writes_no_script_file_and_uses_no_robocopy() {
    for banned in [
        "GetTempPath",
        "$env:TEMP",
        "WriteAll",
        "Start-Process",
        "robocopy",
        ".bat",
    ] {
        assert!(!SCRIPT.contains(banned), "{banned}");
    }
}
#[test]
fn credential_hosts_drop_wildcards_and_argument_breakers() {
    let node = |hostname: &str| crate::settings::RdpNode {
        hostname: hostname.into(),
        ..Default::default()
    };
    let hosts = credential_hosts(&[
        node(" server-1.example.test:3390 "),
        node("*"),
        node(""),
        node("a|b"),
        node("a b"),
        node("x\" /list"),
    ]);
    assert_eq!(hosts, ["server-1.example.test:3390"]);
}

fn exits_with(code: i32) -> Child {
    std::process::Command::new(pc_system32().join("cmd.exe"))
        .args(["/c", &format!("exit {code}")])
        .spawn()
        .expect("start harmless child")
}

fn long_running_child() -> Child {
    std::process::Command::new(pc_system32().join("ping.exe"))
        .args(["-n", "6", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .expect("start harmless child")
}

fn unique_event(label: &str) -> StartedEvent {
    let name = format!(
        r"Local\WinCommanderRemovalTest-{}-{label}",
        std::process::id()
    );
    StartedEvent::create(&name).expect("create event")
}

#[test]
fn a_host_that_exits_before_it_signals_is_reported() {
    for code in [0, 1, 222] {
        let started = unique_event(&format!("exit{code}"));
        let error = wait_for_start(&mut exits_with(code), &started, Duration::from_secs(30))
            .expect_err("an exit without the signal is a failure");
        assert!(error.contains("before it began"), "{error}");
    }
}

#[test]
fn a_host_that_signals_has_started() {
    use windows_sys::Win32::System::Threading::SetEvent;
    let started = unique_event("signal");
    // SAFETY: the handle is open for the life of `started`.
    assert_ne!(unsafe { SetEvent(started.0) }, 0);
    let mut child = long_running_child();
    let result = wait_for_start(&mut child, &started, Duration::from_secs(30));
    let _ = child.kill();
    let _ = child.wait();
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_silent_host_times_out_and_is_stopped() {
    let started = unique_event("silent");
    let mut child = long_running_child();
    let error = wait_for_start(&mut child, &started, Duration::from_millis(300))
        .expect_err("no signal is a failure");
    assert!(error.contains("in time"), "{error}");
    assert!(child.wait().is_ok());
    assert!(child.try_wait().unwrap().is_some());
}
/// Test builds refuse to start the removal script, so `launch_with` takes its
/// failure path here without running anything.
#[test]
fn a_script_that_cannot_start_still_shuts_the_pc_down_when_asked() {
    let shut_downs = std::cell::Cell::new(0);
    let mut request = removal(r"C:\x\WinCommander.exe");
    assert!(launch_with(&request, Duration::from_millis(10), || shut_downs.set(1)).is_err());
    assert_eq!(shut_downs.get(), 0);
    request.shutdown = true;
    assert!(launch_with(&request, Duration::from_millis(10), || shut_downs.set(1)).is_err());
    assert_eq!(shut_downs.get(), 1);
}

#[test]
fn the_script_signals_the_app_before_it_waits_for_it_or_removes_anything() {
    let signal = SCRIPT.find("WC_STARTED_EVENT").expect("signals");
    for later in ["Get-Process", "Remove-WcData -Path", "sc.exe"] {
        assert!(signal < SCRIPT.find(later).expect(later), "{later}");
    }
}
