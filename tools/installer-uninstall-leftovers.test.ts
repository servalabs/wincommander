import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { randomUUID } from "node:crypto";

// What a full uninstall must leave behind (WinCommander 3.7.0 lab, PC01):
//   U1 Fleet-delivered values under SOFTWARE\ServaLabs\WinCommander\FleetPolicy are removed.
//   U2 a Start Menu / Desktop shortcut renamed to the edition label is removed when it is ours.
//   U3 the HiddenMode / CalculatorMode flags under SOFTWARE\WinCommander are removed.
// Group Policy's key, the licence anchors, the tweak snapshots and foreign shortcuts stay.
const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8").replace(/\r\n/g, "\n");
const hookCode = hooks.replace(/^\s*;.*$/gm, "");
const installer = readFileSync("src-tauri/commander-free/nsis/installer.nsi", "utf8").replace(/\r\n/g, "\n");

function macro(name: string): string {
  const start = hooks.indexOf(`!macro ${name} `);
  expect(start).toBeGreaterThan(0);
  return hooks.slice(start, hooks.indexOf("!macroend", start) + "!macroend".length);
}

function preUninstall(): string {
  const start = hooks.indexOf("!macro NSIS_HOOK_PREUNINSTALL");
  return hooks.slice(start, hooks.indexOf("!macroend", start));
}

test("the registry cleanup runs only on a full uninstall, after the Fleet task is gone", () => {
  const body = preUninstall();
  const call = body.indexOf("!insertmacro WC_CLEAR_MACHINE_REGISTRY_STATE HKLM");
  expect(call).toBeGreaterThan(0);
  // Inside the branch that starts at the /UPDATE check, behind the task removal.
  const branchStart = body.lastIndexOf('${GetOptions} $CMDLINE "/UPDATE" $R7', call);
  const branch = body.slice(branchStart, call);
  expect(branch).toContain("${If} ${Errors}");
  expect(branch).toContain("uninstall-task-cleanup");
  // Nothing between the /UPDATE test and the call closes the If, so the call is inside it.
  expect(branch.match(/\$\{If\}/g)!.length).toBeGreaterThan(branch.match(/\$\{EndIf\}/g)?.length ?? 0);
  expect(body.slice(call, body.indexOf("\n", call))).toContain('"SOFTWARE\\ServaLabs\\WinCommander\\FleetPolicy" "SOFTWARE\\WinCommander"');
});

test("the registry cleanup is scoped: no Group Policy key, no recursive delete of the parent keys", () => {
  const cleanup = macro("WC_CLEAR_MACHINE_REGISTRY_STATE");
  // Native 64-bit view, restored afterwards (the uninstall entry lives in SetContext's view).
  expect(cleanup.indexOf("SetRegView 64")).toBeGreaterThan(0);
  expect(cleanup.trimEnd().endsWith("SetRegView lastused\n!macroend")).toBe(true);
  expect(cleanup).toContain('DeleteRegKey ${hive} "${fleetPolicyKey}"');
  expect(cleanup).toContain('DeleteRegValue ${hive} "${modeFlagsKey}" "HiddenMode"');
  expect(cleanup).toContain('DeleteRegValue ${hive} "${modeFlagsKey}" "CalculatorMode"');
  // The mode key only goes when those values were all it held (snapshots live under it).
  expect(cleanup).toContain('DeleteRegKey /ifempty ${hive} "${modeFlagsKey}"');
  expect(cleanup.match(/DeleteRegKey(?! \/ifempty)/g)).toHaveLength(1);
  // Nothing in the hooks may name Group Policy's key or delete the licence-anchor parent.
  expect(hookCode).not.toMatch(/Policies\\ServaLabs/i);
  expect(hookCode).not.toMatch(/DeleteRegKey[^\n]*"SOFTWARE\\ServaLabs\\WinCommander"/i);
  expect(hookCode).not.toMatch(/DeleteRegKey(?! \/ifempty)[^\n]*"SOFTWARE\\WinCommander"/i);
});

test("edition-labelled shortcuts are removed in the uninstall section, only for a real uninstall", () => {
  const body = installer.slice(installer.indexOf("Section Uninstall"));
  const guarded = body.slice(body.indexOf("; Remove shortcuts if not updating"));
  expect(guarded.startsWith("; Remove shortcuts if not updating\n  ${If} $UpdateMode <> 1")).toBe(true);
  const block = guarded.slice(0, guarded.indexOf("; Remove registry information for add/remove programs"));
  for (const folder of ['"$SMPROGRAMS\\$AppStartMenuFolder"', '"$SMPROGRAMS"', '"$DESKTOP"']) {
    expect(block).toContain(`!insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUTS ${folder}`);
  }
  // Names the app's display-label rename can produce; "WinCommander.lnk" has its own exact check.
  const names = macro("WC_REMOVE_OWNED_EDITION_SHORTCUTS");
  expect(names).toContain("WinCommander Pro.lnk");
  expect(names).toContain("WinCommander Free.lnk");
  // A shortcut is deleted only after the ownership test.
  const one = macro("WC_REMOVE_OWNED_EDITION_SHORTCUT");
  expect(one.indexOf("WC_GET_SHORTCUT_TARGET")).toBeLessThan(one.indexOf("Delete "));
  expect(one.indexOf("${If} $R3 = 1")).toBeLessThan(one.indexOf("Delete "));
});

// ---- Real compiled probes (makensis, user level, scratch keys and folders only) ----
const nsisCandidates = [join(process.env["ProgramFiles(x86)"] ?? "", "NSIS", "makensis.exe"), join(process.env.LOCALAPPDATA ?? "", "tauri", "NSIS", "makensis.exe")];
const nsis = nsisCandidates.find((candidate) => existsSync(candidate));
const harness = process.platform !== "win32" || !nsis;

const reg = (...args: string[]) => spawnSync("reg.exe", args, { encoding: "utf8", windowsHide: true });

function compileAndRun(fixture: string, source: string): void {
  writeFileSync(join(fixture, "probe.nsi"), source);
  const compiled = spawnSync(nsis!, ["/V2", join(fixture, "probe.nsi")], { encoding: "utf8", windowsHide: true });
  expect(compiled.stdout + compiled.stderr).not.toMatch(/warning|error/i);
  expect(compiled.status).toBe(0);
  const run = spawnSync(join(fixture, "probe.exe"), ["/S"], { encoding: "utf8", windowsHide: true });
  expect(run.status).toBe(0);
}

function registryScenario(setup: (root: string, add: (key: string, name: string, value: string) => void) => void, check: (exists: (key: string) => boolean, hasValue: (key: string, name: string) => boolean) => void) {
  const fixture = mkdtempSync(join(tmpdir(), "wc-uninstall-registry-"));
  const root = `Software\\WinCommanderUninstallLeftoversTest-${randomUUID()}`;
  const add = (key: string, name: string, value: string) => {
    const result = reg("add", `HKCU\\${root}\\${key}`, "/v", name, "/t", "REG_SZ", "/d", value, "/f", "/reg:64");
    expect(result.status).toBe(0);
  };
  try {
    setup(root, add);
    compileAndRun(
      fixture,
      `Unicode true
Name "Registry probe"
OutFile "${join(fixture, "probe.exe")}"
RequestExecutionLevel user
SilentInstall silent
!include LogicLib.nsh
${macro("WC_CLEAR_MACHINE_REGISTRY_STATE")}
Section
  !insertmacro WC_CLEAR_MACHINE_REGISTRY_STATE HKCU "${root}\\ServaLabs\\FleetPolicy" "${root}\\Mode"
SectionEnd
`,
    );
    const exists = (key: string) => reg("query", `HKCU\\${root}\\${key}`, "/reg:64").status === 0;
    const hasValue = (key: string, name: string) => reg("query", `HKCU\\${root}\\${key}`, "/v", name, "/reg:64").status === 0;
    // Inspect before the finally block deletes the scratch key.
    check(exists, hasValue);
  } finally {
    reg("delete", `HKCU\\${root}`, "/f", "/reg:64");
    rmSync(fixture, { recursive: true, force: true });
  }
}

test.skipIf(harness)("uninstall clears Fleet's values and the mode flags and keeps everything else", () => {
  registryScenario(
    (_root, add) => {
      add("ServaLabs\\FleetPolicy", "LockTelemetryOff", "1");
      add("ServaLabs\\FleetPolicy", "ManagedBannerText", "banner");
      add("ServaLabs\\FleetPolicy\\LockedSettings", "app.persona", "true");
      add("ServaLabs", "Anchor", "licence-floor"); // the parent holds the licence anti-rollback anchors
      add("ServaLabs\\HybridLicence", "Floor", "7");
      add("Mode", "HiddenMode", "0");
      add("Mode", "CalculatorMode", "0");
      add("Mode\\ShellVisibility\\Item", "Snapshot", "original"); // revert data for an applied tweak
    },
    (exists, hasValue) => {
      expect(exists("ServaLabs\\FleetPolicy")).toBe(false);
      expect(hasValue("ServaLabs", "Anchor")).toBe(true);
      expect(hasValue("ServaLabs\\HybridLicence", "Floor")).toBe(true);
      expect(hasValue("Mode", "HiddenMode")).toBe(false);
      expect(hasValue("Mode", "CalculatorMode")).toBe(false);
      expect(hasValue("Mode\\ShellVisibility\\Item", "Snapshot")).toBe(true);
    },
  );
});

test.skipIf(harness)("uninstall removes the mode key too when the two flags were all it held", () => {
  registryScenario(
    (_root, add) => {
      add("Mode", "HiddenMode", "1");
      add("Mode", "CalculatorMode", "1");
    },
    (exists) => expect(exists("Mode")).toBe(false),
  );
});

test.skipIf(harness)("uninstall is silent and succeeds when none of the keys exist", () => {
  registryScenario(
    (_root, add) => add("Unrelated", "Value", "kept"),
    (exists, hasValue) => {
      expect(exists("Mode")).toBe(false);
      expect(hasValue("Unrelated", "Value")).toBe(true);
    },
  );
});

// Shortcut ownership: the real macros with the two COM lookups replaced. The target of a
// shortcut is read from "<name>.target"; no real shell link is created or resolved.
function shortcutScenario(links: Record<string, string | null>) {
  const fixture = mkdtempSync(join(tmpdir(), "wc-uninstall-shortcuts-"));
  const folder = join(fixture, "Programs");
  const install = join(fixture, "Install");
  mkdirSync(folder, { recursive: true });
  mkdirSync(install, { recursive: true });
  const foreignExisting = join(fixture, "elsewhere.exe");
  writeFileSync(foreignExisting, "x");
  // Exists, so only the install-folder prefix rule (not the stranded rule) can remove its link.
  writeFileSync(join(install, "wincommander-free.exe"), "x");
  try {
    for (const [name, target] of Object.entries(links)) {
      writeFileSync(join(folder, name), "lnk");
      if (target !== null) writeFileSync(join(folder, `${name}.target`), target.replace("{install}", install).replace("{foreign}", foreignExisting).replace("{gone}", join(fixture, "gone", "old.exe")));
    }
    compileAndRun(
      fixture,
      `Unicode true
Name "Shortcut probe"
OutFile "${join(fixture, "probe.exe")}"
RequestExecutionLevel user
SilentInstall silent
InstallDir "${install}"
!include LogicLib.nsh
!include x64.nsh
!macro UnpinShortcut shortcut
!macroend
!macro WC_GET_SHORTCUT_TARGET shortcut
  StrCpy $3 ""
  \${If} \${FileExists} "\${shortcut}.target"
    FileOpen $0 "\${shortcut}.target" r
    FileRead $0 $3
    FileClose $0
  \${EndIf}
  Push $3
!macroend
${macro("WC_REMOVE_OWNED_EDITION_SHORTCUT")}
${macro("WC_REMOVE_OWNED_EDITION_SHORTCUTS")}
Section
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUTS "${folder}"
SectionEnd
`,
    );
    return Object.fromEntries(Object.keys(links).map((name) => [name, existsSync(join(folder, name))]));
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

test.skipIf(harness)("a renamed shortcut that targets this install, or nothing that exists, is removed", () => {
  const result = shortcutScenario({
    "WinCommander Pro.lnk": "{gone}",
    "WinCommander Free.lnk": "{install}\\wincommander-free.exe",
  });
  expect(result).toEqual({ "WinCommander Pro.lnk": false, "WinCommander Free.lnk": false });
});

test.skipIf(harness)("a shortcut with one of these names that points at something else that exists stays", () => {
  const result = shortcutScenario({ "WinCommander Pro.lnk": "{foreign}", "WinCommander Free.lnk": null });
  // Free has no readable target at all (for example an app-id link): never ours to delete.
  expect(result).toEqual({ "WinCommander Pro.lnk": true, "WinCommander Free.lnk": true });
});

// The same macros with the real COM lookups, on real .lnk files made by WScript.Shell. This is
// what the stub above cannot show: a 32-bit installer is handed "Program Files (x86)" for a
// 64-bit Program Files target unless the raw path is requested. It needs the Tauri NSIS helper
// (utils.nsh) that a desktop build leaves under src-tauri/target, so it is skipped without one.
const utilsNsh = join("src-tauri", "target", "release", "nsis", "x64", "utils.nsh");
// An existing file that lives in only one of the two Program Files trees, so the test shows the
// WOW64 spelling ("Program Files (x86)" for a 64-bit path) does not make a live program look stranded.
function onlyIn(tree: string, other: string): string | undefined {
  try {
    for (const dir of readdirSync(tree, { withFileTypes: true })) {
      if (!dir.isDirectory()) continue;
      for (const file of readdirSync(join(tree, dir.name), { withFileTypes: true })) {
        if (file.isFile() && /\.(exe|dll)$/i.test(file.name) && !existsSync(join(other, dir.name, file.name))) return join(tree, dir.name, file.name);
      }
    }
  } catch {}
  return undefined;
}
const pf64 = process.env.ProgramW6432 ?? "C:\\Program Files";
const pf32 = process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)";
const programFilesTarget = onlyIn(pf64, pf32);
const programFilesX86Target = onlyIn(pf32, pf64);

function makeLinks(folder: string, links: Record<string, string>) {
  mkdirSync(folder, { recursive: true });
  const lines = Object.entries(links).map(([name, target]) => `$l = $sh.CreateShortcut('${join(folder, name)}'); $l.TargetPath = '${target}'; $l.Save()`);
  const made = spawnSync("powershell.exe", ["-NoProfile", "-Command", `$sh = New-Object -ComObject WScript.Shell; ${lines.join("; ")}`], { encoding: "utf8", windowsHide: true });
  expect(made.status).toBe(0);
}

test.skipIf(harness || !existsSync(utilsNsh) || !programFilesTarget)("with real shell links: ours and stranded ones go, a link to a live program elsewhere stays", () => {
  const fixture = mkdtempSync(join(tmpdir(), "wc-uninstall-reallinks-"));
  const remove = join(fixture, "Remove");
  const keep = join(fixture, "Keep");
  const install = join(fixture, "Install");
  mkdirSync(install, { recursive: true });
  // The exe exists, so only the install-folder prefix rule can remove its link.
  writeFileSync(join(install, "wincommander-free.exe"), "x");
  try {
    makeLinks(remove, { "WinCommander Pro.lnk": join(install, "wincommander-free.exe"), "WinCommander Free.lnk": join(fixture, "gone", "old.exe") });
    // Pro: a 64-bit Program Files program. Free: a System32 program. The x86 one only when this PC has one.
    makeLinks(keep, { "WinCommander Pro.lnk": programFilesTarget!, "WinCommander Free.lnk": join(process.env.SystemRoot ?? "C:\\Windows", "System32", "notepad.exe") });
    if (programFilesX86Target) makeLinks(join(fixture, "KeepX86"), { "WinCommander Pro.lnk": programFilesX86Target });
    compileAndRun(
      fixture,
      `Unicode true
Name "Real link probe"
OutFile "${join(fixture, "probe.exe")}"
RequestExecutionLevel user
SilentInstall silent
InstallDir "${install}"
!include LogicLib.nsh
!include x64.nsh
!include "Win\\COM.nsh"
!include "${join(process.cwd(), utilsNsh)}"
${macro("WC_GET_SHORTCUT_TARGET")}
${macro("WC_REMOVE_OWNED_EDITION_SHORTCUT")}
${macro("WC_REMOVE_OWNED_EDITION_SHORTCUTS")}
Section
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUTS "${remove}"
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUTS "${keep}"
  !insertmacro WC_REMOVE_OWNED_EDITION_SHORTCUTS "${join(fixture, "KeepX86")}"
SectionEnd
`,
    );
    expect(existsSync(join(remove, "WinCommander Pro.lnk"))).toBe(false);
    expect(existsSync(join(remove, "WinCommander Free.lnk"))).toBe(false);
    expect(existsSync(join(keep, "WinCommander Pro.lnk"))).toBe(true);
    expect(existsSync(join(keep, "WinCommander Free.lnk"))).toBe(true);
    if (programFilesX86Target) expect(existsSync(join(fixture, "KeepX86", "WinCommander Pro.lnk"))).toBe(true);
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
});
