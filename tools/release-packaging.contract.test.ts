import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

const packageJson = JSON.parse(readFileSync("package.json", "utf8")) as {
  scripts: Record<string, string>;
  dependencies: Record<string, string>;
};
const cargoLock = readFileSync("src-tauri/Cargo.lock", "utf8");
const baseConfig = JSON.parse(readFileSync("src-tauri/commander-free/tauri.conf.json", "utf8")) as {
  bundle: {
    resources: string[];
    targets: string | string[];
    windows: {
      nsis: {
        installMode: string;
        installerHooks?: string;
        template?: string;
        startMenuFolder?: string;
      };
    };
  };
};
const releaseTool = readFileSync("tools/build-tauri-release.ts", "utf8");
const manifest = readFileSync("src-tauri/commander-free/app.manifest", "utf8");
const buildScript = readFileSync("src-tauri/commander-free/build.rs", "utf8");
const releaseWorkflow = readFileSync(".github/workflows/release.yml", "utf8");
const legacyLaunchMigration = readFileSync(
  "src-tauri/commander-free/nsis/migrate-legacy-user-launches.ps1",
  "utf8",
);
const closeInstalledApp = readFileSync(
  "src-tauri/commander-free/nsis/close-installed-app.ps1",
  "utf8",
);
const elevatedLaunchers = readFileSync(
  "src-tauri/commander-free/nsis/configure-elevated-launchers.ps1",
  "utf8",
);
const proInstaller = readFileSync("src-tauri/commander-free/src/pro_install.rs", "utf8");
const proProcessUpdate = readFileSync("src-tauri/commander-free/src/pro_update_process.rs", "utf8");
const sharedSettingsRepair = readFileSync(
  "src-tauri/commander-free/nsis/repair-shared-settings.ps1",
  "utf8",
);
const sharedSettingsRepairTest = readFileSync("tools/test-shared-settings-repair.ps1", "utf8");

describe("Free machine-wide release packaging", () => {
  test("keeps Tauri plugin Rust and JavaScript minor versions aligned", () => {
    for (const plugin of ["autostart", "dialog", "fs", "process", "shell", "updater"]) {
      const rust = cargoLock.match(new RegExp(`\\[\\[package\\]\\]\\r?\\nname = "tauri-plugin-${plugin}"\\r?\\nversion = "(\\d+\\.\\d+)\\.`));
      const js = packageJson.dependencies[`@tauri-apps/plugin-${plugin}`]?.match(/^(\d+\.\d+)\./);
      expect(rust?.[1], `${plugin} Rust lock version`).toBeDefined();
      expect(js?.[1], `${plugin} JavaScript package version`).toBeDefined();
      expect(rust?.[1], `${plugin} release version mismatch`).toBe(js?.[1]);
    }
  });

  test("uses a shared Program Files install and a product-specific Start Menu location", () => {
    expect(baseConfig.bundle.targets).toBe("nsis");
    expect(baseConfig.bundle.windows.nsis.installMode).toBe("perMachine");
    expect(baseConfig.bundle.windows.nsis.installerHooks).toBe("nsis/hooks.nsh");
    expect(baseConfig.bundle.windows.nsis.template).toBe("nsis/installer.nsi");
    // The app lives in Program Files, so every Windows account gets one safe,
    // shared executable. A product folder avoids a collision with root-level
    // shortcuts left by earlier releases.
    expect(baseConfig.bundle.windows.nsis.startMenuFolder).toBe("ServaLabs\\WinCommander");
  });

  test("bundles its machine service but leaves the entitled Pro helper to its verified runtime installer", () => {
    expect(baseConfig.bundle.resources).not.toContain("resources/wincommander-svc.exe");
    expect(baseConfig.bundle.resources).not.toContain("resources/wincommander-pro.exe");
    expect(baseConfig.bundle.resources).not.toContain("resources/EncVolKm.sys");
    expect(releaseTool).toContain("commander-svc");
    expect(releaseTool).toContain("wincommander-svc.exe");
    expect(releaseTool).not.toContain("commander-pro");
    expect(releaseTool).not.toContain("wincommander-pro.exe");
    expect(releaseTool).not.toContain('run(["bun", "run", "hash-pro"], "WinCommander Pro service-helper hash")');
    expect(releaseTool).not.toContain("EncVolKm.sys");
    expect(releaseTool).toContain('const contextShredResource = "resources/wincommander-context-shred.exe"');
    expect(releaseTool).toContain("copyFileSync(contextShredBuildPath, stagedContextShredPath)");
    expect(releaseTool).toContain('config.bundle.targets = ["nsis"]');
    expect(releaseTool).toContain('CARGO_PROFILE_RELEASE_LTO: "false"');
    expect(packageJson.scripts["build:free:release-installer"]).toContain("bun run tools/build-tauri-release.ts");

    const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
    expect(hooks).toContain('"${WC_SC_EXE}" create ${WC_SERVICE_NAME}');
    expect(hooks).toContain('!define WC_SC_EXE "$SYSDIR\\sc.exe"');
    expect(hooks).toContain('DisplayName= "${WC_SERVICE_DISPLAY_NAME}"');
    expect(hooks).toContain('!define WC_SERVICE_DISPLAY_NAME "WinCommander Service"');
    expect(hooks).toContain('"${WC_SC_EXE}" description ${WC_SERVICE_NAME} "${WC_SERVICE_DESCRIPTION}"');
    // Elevated setup never resolves a system tool or PowerShell through PATH.
    expect(hooks).not.toMatch(/ExecToStack(?: \/TIMEOUT=\d+)? '(?:sc|net|icacls|cmd|powershell)(?:\.exe)? /);
    expect(hooks).toContain("WC_STOP_OWNED_SERVICE_OR_ABORT");
    expect(hooks).toContain("WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT");
    expect(hooks).toContain("close-installed-app.ps1");
    expect(hooks).toContain('!insertmacro WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT "preinstall"');
    expect(hooks).toContain('!insertmacro WC_CLOSE_OWNED_DESKTOP_APP_OR_ABORT "uninstall"');
    expect(hooks).toContain("Win32_Process.ExecutablePath matching rather than a broad `/IM` kill");
    expect(closeInstalledApp).toContain("Win32_Process");
    expect(closeInstalledApp).toContain("$process.ExecutablePath");
    expect(closeInstalledApp).toContain("taskkill.exe\" /PID $processId");
    expect(closeInstalledApp).toContain("/PID $processId /F");
    expect(closeInstalledApp).toContain("Normal close request for WinCommander process ID $processId was refused; waiting before forced shutdown");
    expect(closeInstalledApp).toContain("Forced close request for WinCommander process ID $processId");
    expect(closeInstalledApp).not.toContain(" /IM ");
    expect(proProcessUpdate).toContain("QueryFullProcessImageNameW");
    expect(proProcessUpdate).toContain("std::fs::canonicalize(image)");
    expect(proProcessUpdate).toContain("TerminateProcess(handle.as_raw_handle()");
    expect(proProcessUpdate).toContain("WaitForSingleObject(handle.as_raw_handle()");
    expect(proInstaller).toContain("update_guard::Maintenance::begin(&install_path)");
    expect(proInstaller).toContain("update_replace::replace_with_metadata");
    expect(proInstaller).toContain("atomic_replace_shared_file");
    expect(proInstaller).toContain("MACHINE_PRO_UPDATE_FLAG");
    expect(proInstaller).toContain("ShellExecuteExW");
    expect(proInstaller).toContain("if !crate::startup_elevation::is_current_process_elevated()");
    expect(hooks).toContain("configure-elevated-launchers.ps1");
    expect(hooks).toContain("WC_REMOVE_AUTOSTART_ROUTES_OR_ABORT");
    expect(hooks).toContain("-RemoveAutostartRoutes -RemoveManualLauncher -RemoveAutostartPreference");
    expect(hooks).toContain("could not configure its required automatic startup route");
    expect(elevatedLaunchers).toContain("$manualTaskName = 'WinCommander Administrator Launcher'");
    expect(elevatedLaunchers).toContain("$autostartTaskName = 'WinCommander Sign-in Startup'");
    expect(elevatedLaunchers).toContain("$taskFolderPath = '\\WinCommander\\'");
    expect(elevatedLaunchers).not.toContain("-Argument '--elevated-relaunch $(Arg0)'");
    expect(elevatedLaunchers).not.toContain("Description 'System Maintenance");
    expect(elevatedLaunchers).toContain("$obsoleteElevatedAutostartTaskName = 'WinCommander Elevated Autostart'");
    expect(elevatedLaunchers).toContain("Register-LogonRouterTask");
    expect(elevatedLaunchers).toContain("Remove-OwnedRunValues");
    expect(elevatedLaunchers).toContain("WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run");
    expect(elevatedLaunchers).toContain("$PreserveAutostartPreference");
    expect(elevatedLaunchers).toContain("AutostartEnabled");
    expect(elevatedLaunchers).toContain("Get-OptionalRegistryValue");
    expect(elevatedLaunchers).toContain("Remove-AllAutostartTasks");
    expect(elevatedLaunchers).toContain("Test-TaskActionOwnership");
    expect(elevatedLaunchers).toContain("System Update Service");
    expect(elevatedLaunchers).toContain("$Task.State -eq 'Disabled'");
    expect(elevatedLaunchers).toContain("-Argument '--autostart'");
    expect(elevatedLaunchers).toContain("--elevated-relaunch --autostart");
    expect(hooks).toContain("WC_SERVICE_STOP_TIMEOUT_SECONDS 135");
    expect(hooks).toContain("SCM's STATE, CHECKPOINT and WAIT_HINT");
    expect(hooks).toContain('!insertmacro WC_STOP_OWNED_SERVICE_OR_ABORT "uninstall" "un"');
    expect(hooks).toContain('!insertmacro WC_DELETE_OWNED_SERVICE_OR_ABORT "uninstall"');
    expect(hooks).toContain('"${WC_SC_EXE}" delete ${WC_SERVICE_NAME}');
    expect(hooks).toContain("installer-lifecycle.log");
    expect(hooks).toContain('nsExec::ExecToStack \'"${WC_SC_EXE}" query ${WC_SERVICE_NAME}\'');
    expect(hooks).not.toContain("cmd.exe /c sc query ${WC_SERVICE_NAME} ^| findstr");
    expect(hooks).toContain("WC_LEGACY_LAUNCH_MIGRATION");
    expect(hooks).toContain("WC_REPAIR_SHARED_MACHINE_DATA_ACL_OR_ABORT");
    expect(hooks).toContain("repair-shared-settings.ps1");
    expect(hooks).toContain("shared-settings-repair");
    expect(hooks).not.toContain("/A /R /D Y");
    expect(hooks).not.toContain("/T /C");
    expect(elevatedLaunchers).toContain("-MultipleInstances Parallel");
    expect(elevatedLaunchers).not.toContain("-MultipleInstances IgnoreNew");
    expect(hooks).toContain('!insertmacro WC_REPAIR_SHARED_MACHINE_DATA_ACL_OR_ABORT "postinstall"');
    expect(hooks).toContain("NSIS_HOOK_PREINSTALL");
    expect(hooks).toContain("WinCommander-license_cache.upgrade-backup.json");
    expect(hooks).toContain("wincommander-migrate-legacy-user-launches.ps1");
    expect(hooks).toContain("-PreserveAutostartPreference");
    expect(hooks).toContain("-SharedExecutable");
    expect(legacyLaunchMigration).toContain("ProfileList");
    expect(legacyLaunchMigration).toContain("wincommander-free.exe");
    expect(legacyLaunchMigration).toContain("WinCommander launch-route cleanup");
    expect(legacyLaunchMigration).toContain("'resources', 'scripts'");
    expect(legacyLaunchMigration).toContain("file-search");
    expect(legacyLaunchMigration).toContain("HKEY_USERS");
    expect(legacyLaunchMigration).not.toContain("reg.exe load");
    expect(legacyLaunchMigration).not.toContain("reg.exe unload");
    expect(legacyLaunchMigration).toContain("Test-ProfileHiveUnavailable");
    expect(legacyLaunchMigration).toContain("registryHivesDeferred");
    expect(legacyLaunchMigration).toContain("deferredRegistryHives");
    expect(legacyLaunchMigration).toContain("RunOnce");
    expect(legacyLaunchMigration).toContain("Join-Path $profile.Path 'Desktop'");
    expect(legacyLaunchMigration).toContain("startupShortcutsRemoved");
    expect(legacyLaunchMigration).toContain("[Environment]::GetFolderPath([Environment+SpecialFolder]::CommonStartup)");
    expect(legacyLaunchMigration).toContain("Test-NoReparsePoint");
    expect(legacyLaunchMigration).not.toContain("Remove-Item -LiteralPath $payloadPath -Recurse");
    expect(legacyLaunchMigration).not.toContain("-Filter '*.lnk' -File -Recurse");
    expect(legacyLaunchMigration).not.toContain("Remove-Item -LiteralPath $legacyRoot");
    expect(hooks).not.toContain("WC_PRO_PAYLOAD");
    expect(hooks).not.toContain("WC_PRO_EXE");
    expect(hooks).toContain('"${WC_NET_EXE}" localgroup "WinCommander Vault Policy Administrators" /add');
    expect(hooks).toContain("wincommander-grant-vault-policy-group.ps1");
    expect(hooks).not.toContain("%USERNAME%");
    expect(hooks).not.toContain('Abort "WinCommander could not create the Vault Policy Administrators group."');
    expect(hooks).not.toContain('Abort "WinCommander could not grant Vault policy administration to the installing account."');
    expect(hooks).not.toContain("sc.exe delete WinCommanderEncVol");
    expect(hooks).not.toContain("sc.exe delete VeraCrypt");
  });

  test("builds the Free installer without a private Pro workspace or token", () => {
    expect(releaseWorkflow).not.toContain("Checkout required private Pro sidecar source");
    expect(releaseWorkflow).not.toContain("WINCOMMANDER_PRO_READ_TOKEN");
    expect(releaseWorkflow).not.toContain("servalabs/wincommander-pro");
  });

  test("keeps the desktop process and bundled Explorer helper at the caller's privilege", () => {
    expect(manifest).toContain('requestedExecutionLevel level="asInvoker"');
    expect(manifest).not.toContain("highestAvailable");
    expect(manifest).not.toContain("requireAdministrator");
    expect(buildScript).toContain('const AS_INVOKER_LEVEL: &str = r#"level="asInvoker""#;');

    const helperManifest = readFileSync("src-tauri/commander-context-shred/app.manifest", "utf8");
    expect(helperManifest).toContain('requestedExecutionLevel level="asInvoker"');
    expect(helperManifest).not.toContain("highestAvailable");
    expect(helperManifest).not.toContain("requireAdministrator");
  });

  test("repairs shared settings ACLs without PowerShell Security cmdlets or wrapper-only properties", () => {
    expect(sharedSettingsRepair).toContain("Add-Type -AssemblyName System.IO.FileSystem.AccessControl");
    expect(sharedSettingsRepair).toContain("FileSystemAclExtensions]::SetAccessControl");
    expect(sharedSettingsRepair).toContain("$entry.SetAccessControl");
    expect(sharedSettingsRepair).toContain("$acl = Get-EntrySecurity $Path $Directory");
    expect(sharedSettingsRepair).not.toContain("$acl.SetOwner");
    expect(sharedSettingsRepair).toContain("Shared settings ownership verification failed.");
    expect(sharedSettingsRepair).not.toMatch(/^\s*(Get|Set)-Acl\b/m);
    expect(sharedSettingsRepairTest).toContain("GetSecurityDescriptorSddlForm");
    expect(sharedSettingsRepairTest).not.toContain(".Sddl");
  });

  test("updates remove the Defender cloud policy older Block Telemetry versions wrote", () => {
    const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
    const repairCall = hooks.indexOf("wincommander-repair-defender-cloud-policy.ps1\"'");
    expect(hooks).toContain("WC_REPAIR_DEFENDER_CLOUD_POLICY");
    expect(repairCall).toBeGreaterThan(hooks.indexOf("!macro NSIS_HOOK_POSTINSTALL"));
    expect(repairCall).toBeLessThan(hooks.indexOf("!macro NSIS_HOOK_PREUNINSTALL"));
    // A 32-bit host would read the redirected registry view.
    expect(hooks.lastIndexOf("WC_SELECT_NATIVE_POWERSHELL $R8", repairCall)).toBeGreaterThan(
      hooks.lastIndexOf("migrate-system-maintenance-tasks.ps1\"'", repairCall),
    );
    expect(hooks).toContain('"defender-cloud-policy-repair"');
  });

  test("preserves a licence across updates and releases its seat on explicit uninstall", () => {
    expect(releaseWorkflow).toContain("Verify Free setup installs and removes the machine-wide installation");
    expect(releaseWorkflow).toContain('Join-Path $env:ProgramFiles "WinCommander\\wincommander-free.exe"');
    expect(releaseWorkflow).toContain('Join-Path $env:ProgramFiles "WinCommander\\uninstall.exe"');
    expect(releaseWorkflow).toContain("The Free setup did not create and start WinCommanderSvc.");
    expect(releaseWorkflow).toContain("The NSIS uninstaller did not remove WinCommanderSvc.");

    const verification = releaseWorkflow.slice(
      releaseWorkflow.indexOf("Verify Free setup installs and removes the machine-wide installation"),
      releaseWorkflow.indexOf("Verify bundled shared media"),
    );
    expect(verification).toContain("-Verb RunAs");
    expect(verification).toContain("NSIS lifecycle diagnostic:");
    // Expected task values come from the installer script, so a rename there fails here
    // instead of in the release run.
    const installerValue = (name: string) => {
      const value = elevatedLaunchers.match(new RegExp(`^\\$${name} = '([^']*)'`, "m"))?.[1];
      expect(value, `$${name} in configure-elevated-launchers.ps1`).toBeDefined();
      return value!;
    };
    expect(verification).toContain(`$taskPath = "${installerValue("taskFolderPath")}"`);
    expect(verification).toContain(`-ne '${installerValue("taskFolderSddl")}'`);
    for (const [task, sid, args] of [
      ["autostartTaskName", "usersSid", "--autostart"],
      ["manualTaskName", "administratorsSid", "--elevated-relaunch"],
    ] as const) {
      expect(elevatedLaunchers).toContain(`-Execute $targetPath -Argument '${args}'`);
      expect(verification).toContain(`Name = "${installerValue(task)}"; GroupSid = "${installerValue(sid)}"; Arguments = "${args}"`);
    }
    expect(verification).not.toContain("$(Arg0)");
    expect(verification).not.toContain("System Maintenance");
    expect(verification).not.toContain('Get-ScheduledTask -TaskName $taskName -ErrorAction Stop');
    expect(verification).not.toContain("$env:LOCALAPPDATA");

    const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
    const uninstallHook = hooks.slice(
      hooks.indexOf("!macro NSIS_HOOK_PREUNINSTALL"),
      hooks.indexOf("!macroend", hooks.indexOf("!macro NSIS_HOOK_PREUNINSTALL")),
    );
    expect(hooks).toContain('${GetOptions} $CMDLINE "/UPDATE" $R7');
    expect(hooks).toContain("An update must retain");
    expect(hooks).toContain("!macro WC_RELEASE_LICENSE_SEAT_OR_ABORT");
    expect(hooks).toContain("--release-license-seat");
    expect(uninstallHook).toContain("!insertmacro WC_RELEASE_LICENSE_SEAT_OR_ABORT");
    expect(hooks).toContain("SHGetFolderPathW");
    expect(hooks).not.toContain('ReadEnvStr $R5 "ProgramData"');
    expect(hooks).not.toContain('RMDir /r "$R5\\WinCommander"');
    expect(hooks.indexOf('${GetOptions} $CMDLINE "/UPDATE" $R7')).toBeLessThan(
      hooks.indexOf('wc_remove_machine_data_next:'),
    );
    expect(hooks).toContain('license_cache.json');
    expect(hooks).toContain('"${WC_ICACLS_EXE}" "$R5\\WinCommander" /inheritance:r');
    // Even if retaining the licence prevents removal of the parent directory,
    // an explicit uninstall clears permission policies but retains cleanup authority.
    const preserveFailure = uninstallHook.slice(
      uninstallHook.indexOf("wc_preserve_license_failed:"),
      uninstallHook.indexOf("wc_restore_license_failed:"),
    );
    expect(preserveFailure).toContain('Delete "$R5\\WinCommander\\policy\\vault-access-v1.json"');
    expect(uninstallHook).not.toContain('Delete "$R5\\WinCommander\\policy\\vault-active-mounts-v1.json"');
    expect(uninstallHook).toContain('StrCmp $R1 "vault-active-mounts-v1.json" wc_remove_policy_data_skip');
    expect(uninstallHook).toContain('StrCmp $R1 "policy" wc_remove_machine_data_skip');
    expect(preserveFailure).toContain('Delete "$R5\\WinCommander\\policy\\vault-personal-v1.json"');
    expect(preserveFailure).toContain('uninstall-remove-vault-policy');
    expect(hooks).not.toContain('IfFileExists "$PROGRAMDATA\\');
    expect(hooks).not.toContain('IfFileExists "$COMMONAPPDATA\\');
    expect(hooks).not.toContain('RMDir /r "$LOCALAPPDATA\\WinCommander"');
    expect(hooks).toContain("never the complete LocalAppData product directory");
  });

  test("manual NSIS setup replaces the installed app in place before any old uninstaller can run", () => {
    const template = readFileSync("src-tauri/commander-free/nsis/installer.nsi", "utf8");
    const reinstall = template.slice(template.indexOf("Function PageReinstall"), template.indexOf("FunctionEnd", template.indexOf("Function PageReinstall")));
    expect(reinstall).toMatch(/\$WixMode != 1\r?\n\s+!if "\$\{ALLOWDOWNGRADES\}" == "true"\r?\n\s+Abort/);
    expect(reinstall).toMatch(/!else\r?\n\s+\$\{If\} \$R0 != -1\r?\n\s+Abort/);
    expect(reinstall.indexOf("${If} $WixMode != 1")).toBeLessThan(reinstall.indexOf("${If} $R0 = 0"));
    expect(template).toContain('Page custom PageReinstall PageLeaveReinstall');
    expect(template).toContain('ExecWait \'$R1\' $0');
    expect(template).toContain('Function un.onInit');
    expect(template).toContain('Section Uninstall');
    expect(template).toContain('!include "Win\\RestartManager.nsh"');
    expect(template.match(/!insertmacro CheckIfAppIsRunning "\$INSTDIR\\\$\{MAINBINARYNAME\}\.exe"/g)).toHaveLength(2);
    expect(template).not.toContain('CheckIfAppIsRunning "${MAINBINARYNAME}.exe"');
    const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
    expect(hooks).toContain('!define WC_REPAIR_VAULT_DRIVER_ACCESS "${__FILEDIR__}\\..\\..\\..\\tools\\repair-vault-driver-access.ps1"');
    expect(hooks).toContain('IfFileExists "$R5\\WinCommander\\bin\\engine" 0 wc_no_driver_access_repair');
    expect(hooks.indexOf('"vault-driver-access-repair"')).toBeLessThan(hooks.indexOf('"${WC_SC_EXE}" start ${WC_SERVICE_NAME}'));
  });
});
