// SPDX-License-Identifier: AGPL-3.0-or-later
use super::{
    build_powershell_block_command, build_powershell_command, powershell_block_not_started,
    POWERSHELL_UTF8_OUTPUT,
};
use std::os::windows::process::CommandExt;
use std::{
    io::Write,
    process::Command,
    time::{Duration, Instant},
};

#[test]
fn hidden_backend_preserves_unicode_json_on_redirected_stdout() {
    let (mut command, _) = build_powershell_command();
    let mut child = command.spawn().expect("start backend host");
    let script = format!("{POWERSHELL_UTF8_OUTPUT}@{{ value = ([string][char]0x201c + [char]0x0905 + [char]0x201d) }} | ConvertTo-Json -Compress\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid UTF-8 JSON");
    assert_eq!(json["value"], "“अ”");
}

#[test]
#[ignore = "run separately in CI to avoid parallel PowerShell process contention"]
fn hidden_backend_reads_acls_without_foreign_parent_modules() {
    let fixture = tempfile::tempdir().expect("create disposable ACL fixture");
    let file = fixture.path().join("sentinel.txt");
    std::fs::write(&file, "harmless ACL fixture").unwrap();
    let foreign_path = fixture.path().join("foreign-modules");
    let inherited = std::env::var("PSModulePath").unwrap_or_default();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "backend::powershell_host_tests::acl_probe_in_foreign_parent",
            "--ignored",
            "--nocapture",
        ])
        .env(
            "PSModulePath",
            format!("{};{inherited}", foreign_path.display()),
        )
        .env("WINCMD_TEST_FOREIGN_MODULE_PATH", &foreign_path)
        .env("WINCMD_TEST_ACL_DIRECTORY", fixture.path())
        .env("WINCMD_TEST_ACL_FILE", &file)
        .creation_flags(0x08000000)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start isolated backend regression probe");
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("backend ACL regression probe exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "isolated backend ACL probe failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "isolated helper invoked by hidden_backend_reads_acls_without_foreign_parent_modules"]
fn acl_probe_in_foreign_parent() {
    assert!(std::env::var_os("WINCMD_TEST_ACL_FILE").is_some());
    let (mut command, _) = build_powershell_command();
    let mut child = command.spawn().expect("start actual hidden backend host");
    // One statement avoids stdin's interactive multiline-block terminator.
    let script = concat!(
        "& { $ErrorActionPreference='Stop'; ",
        "if (($env:PSModulePath -split ';') -contains $env:WINCMD_TEST_FOREIGN_MODULE_PATH) ",
        "{ throw 'Foreign PowerShell module path reached backend' }; ",
        "foreach ($path in @($env:WINCMD_TEST_ACL_DIRECTORY,$env:WINCMD_TEST_ACL_FILE)) ",
        "{ $acl=Get-Acl -LiteralPath $path -ErrorAction Stop; ",
        "if (-not $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value) ",
        "{ throw 'ACL owner was not read' } }; ",
        "$registryAcl=Get-Acl -Path 'HKLM:\\SOFTWARE' -ErrorAction Stop; ",
        "if (-not $registryAcl.GetOwner([Security.Principal.SecurityIdentifier]).Value) ",
        "{ throw 'Registry ACL owner was not read' }; ",
        "$module=Get-Module Microsoft.PowerShell.Security; ",
        "if (-not $module.Path.StartsWith($PSHOME,[StringComparison]::OrdinalIgnoreCase)) ",
        "{ throw 'Wrong PowerShell Security module loaded' }; ",
        "[Console]::Out.Write('backend-acl-ok') }\n"
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "hidden backend failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "backend-acl-ok"
    );
}

fn run_block_host(script: &str, marker: Option<&std::path::Path>) -> std::process::Output {
    let (mut command, _) = build_powershell_block_command();
    if let Some(marker) = marker {
        command.env("WINCMD_TEST_MARKER", marker);
    }
    let mut child = command.spawn().expect("start block backend host");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn block_host_runs_a_multi_statement_bundle_with_utf8_source() {
    // Multi-line function bodies, a script-scope value set between them and a
    // non-ASCII literal: what the typed-input host handled worst.
    let script = format!(
        "{POWERSHELL_UTF8_OUTPUT}$script:Greeting = 'नमस्ते — ok'\n\nfunction Get-Fixture {{\n    param([string]$Name)\n\n    @{{ greeting = $script:Greeting; name = $Name }}\n}}\n\nGet-Fixture -Name 'block' | ConvertTo-Json -Compress\n"
    );
    let output = run_block_host(&script, None);
    assert!(
        output.status.success(),
        "block host failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).expect("valid UTF-8 JSON");
    assert_eq!(json["greeting"], "नमस्ते — ok");
    assert_eq!(json["name"], "block");
}

#[test]
fn block_host_reports_an_uncompilable_script_before_running_any_of_it() {
    let fixture = tempfile::tempdir().expect("create marker directory");
    let marker = fixture.path().join("ran.txt");
    let script =
        "Set-Content -LiteralPath $env:WINCMD_TEST_MARKER -Value ran\nfunction Broken {\n";
    let output = run_block_host(script, Some(&marker));
    assert!(powershell_block_not_started(&output));
    assert!(
        !marker.exists(),
        "a refused block must not have run its first statement"
    );
}

#[test]
fn block_host_stops_at_a_top_level_throw() {
    let fixture = tempfile::tempdir().expect("create marker directory");
    let marker = fixture.path().join("ran.txt");
    let script = "throw 'Administrator elevation is required'\nSet-Content -LiteralPath $env:WINCMD_TEST_MARKER -Value ran\n";
    let output = run_block_host(script, Some(&marker));
    assert!(!output.status.success());
    assert!(!powershell_block_not_started(&output));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Administrator elevation is required"));
    assert!(
        !marker.exists(),
        "statements after a failed guard must not run"
    );
}

#[test]
fn block_host_preserves_output_and_the_script_exit_code() {
    let output = run_block_host("[Console]::Out.Write('receipt')\nexit 7\n", None);
    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"receipt");
}

#[test]
fn every_backend_module_parses_on_windows_powershell() {
    // A block host compiles a whole bundle at once, so one module with a
    // syntax error would stop every command that loads it.
    let scripts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts");
    let (mut command, _) = build_powershell_block_command();
    command.env("WINCMD_TEST_SCRIPTS", &scripts);
    let mut child = command.spawn().expect("start block backend host");
    let script = r#"$failures = @()
$files = @(Get-ChildItem -LiteralPath $env:WINCMD_TEST_SCRIPTS -Recurse -Filter *.ps1)
foreach ($file in $files) {
    $tokens = $null
    $errors = $null
    $text = [IO.File]::ReadAllText($file.FullName, [Text.UTF8Encoding]::new($false))
    [void][System.Management.Automation.Language.Parser]::ParseInput($text, [ref]$tokens, [ref]$errors)
    if ($errors.Count -gt 0) {
        $failures += ($file.Name + ':' + $errors[0].Extent.StartLineNumber + ' ' + $errors[0].Message)
    }
}
[Console]::Out.Write(([string]$files.Count) + '|' + ($failures -join '; '))
"#;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    let (count, failures) = report.split_once('|').expect("parser report");
    assert!(count.parse::<usize>().unwrap_or(0) > 40, "modules were not found: {report}");
    assert_eq!(failures, "", "modules that do not parse on Windows PowerShell");
}