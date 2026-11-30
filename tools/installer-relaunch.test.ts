import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const installer = readFileSync("src-tauri/commander-free/nsis/installer.nsi", "utf8").replace(/\r\n/g, "\n");

function extractFunction(name: string): string {
  const start = installer.indexOf(`Function ${name}\n`);
  expect(start).toBeGreaterThanOrEqual(0);
  const end = installer.indexOf("FunctionEnd\n", start) + "FunctionEnd\n".length;
  return installer.slice(start, end);
}

test("the Finish page hides its Run checkbox during an update", () => {
  const finish = installer.slice(installer.indexOf("; 8. Finish page"), installer.indexOf("!insertmacro MUI_PAGE_FINISH"));
  expect(finish).toContain("!define MUI_PAGE_CUSTOMFUNCTION_SHOW HideRunCheckboxOnUpdate");
  expect(extractFunction("HideRunCheckboxOnUpdate")).toContain("${IfThen} $UpdateMode = 1 ${|} ShowWindow $mui.FinishPage.Run ${SW_HIDE} ${|}");
});

test("every launch goes through the de-elevating RunAsUser helper", () => {
  const launches = [extractFunction("RunMainBinary"), extractFunction(".onInstSuccess")].join("");
  expect(launches).not.toMatch(/^\s*(Exec|ExecShell|ExecWait)\b/m);
  expect(launches.match(/nsis_tauri_utils::RunAsUser/g)?.length).toBe(3);
});

const nsisCandidates = [join(process.env["ProgramFiles(x86)"] ?? "", "NSIS", "makensis.exe"), join(process.env.LOCALAPPDATA ?? "", "tauri", "NSIS", "makensis.exe")];
const nsis = nsisCandidates.find((candidate) => existsSync(candidate));
const harness = process.platform !== "win32" || !nsis;

// Compiles the real RunMainBinary and .onInstSuccess into a user-level fixture.
// RunAsUser is replaced by a log line, so nothing is ever started. `/FINISHRUN`
// stands for a GUI user leaving the Finish page's Run checkbox ticked, and
// `/SILENTMODE` for NSIS's own silent flag, which the fixture itself always uses.
function launchesFor(args: string[]): string[] {
  const fixture = mkdtempSync(join(tmpdir(), "wc-installer-relaunch-"));
  const log = join(fixture, "launches.log");
  try {
    const functions = [extractFunction("RunMainBinary"), extractFunction(".onInstSuccess")]
      .join("\n")
      .replaceAll("nsis_tauri_utils::RunAsUser", "!insertmacro FakeRunAsUser")
      .replaceAll("${OrIf} ${Silent}", "${OrIf} $FixtureSilent = 1");
    const source = `Unicode true
Name "Relaunch fixture"
OutFile "${join(fixture, "fixture.exe")}"
RequestExecutionLevel user
SilentInstall silent
InstallDir "${fixture}"
!include LogicLib.nsh
!include FileFunc.nsh
!define MAINBINARYNAME "wincommander-free"
Var PassiveMode
Var UpdateMode
Var FixtureSilent
!macro FakeRunAsUser program arguments
  FileOpen $9 "${log}" a
  FileSeek $9 0 END
  FileWrite $9 "\${program}|\${arguments}$\\n"
  FileClose $9
!macroend
!macro FixtureFlag flag target
  StrCpy \${target} 0
  \${GetOptions} $CMDLINE "\${flag}" $0
  \${IfNot} \${Errors}
    StrCpy \${target} 1
  \${EndIf}
!macroend
${functions}
Section
  !insertmacro FixtureFlag "/P" $PassiveMode
  !insertmacro FixtureFlag "/UPDATE" $UpdateMode
  !insertmacro FixtureFlag "/SILENTMODE" $FixtureSilent
  !insertmacro FixtureFlag "/FINISHRUN" $1
  \${IfThen} $1 = 1 \${|} Call RunMainBinary \${|}
SectionEnd
`;
    writeFileSync(join(fixture, "fixture.nsi"), source);
    const compiled = spawnSync(nsis!, ["/V2", join(fixture, "fixture.nsi")], { encoding: "utf8", windowsHide: true });
    expect(compiled.stdout + compiled.stderr).not.toMatch(/warning|error/i);
    expect(compiled.status).toBe(0);
    const run = spawnSync(join(fixture, "fixture.exe"), ["/S", ...args], { encoding: "utf8", windowsHide: true });
    expect(run.status).toBe(0);
    if (!existsSync(log)) return [];
    const app = `${fixture}\\wincommander-free.exe|`;
    return readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => (line.startsWith(app) ? line.slice(app.length) : `UNEXPECTED ${line}`));
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

test.skipIf(harness)("an in-app update relaunches once and drops the old elevated-relaunch marker", () => {
  expect(launchesFor(["/P", "/UPDATE", "/R", "/ARGS", "--elevated-relaunch"])).toEqual(["--after-update"]);
});

test.skipIf(harness)("an in-app update without /R still relaunches exactly once", () => {
  expect(launchesFor(["/P", "/UPDATE"])).toEqual(["--after-update"]);
});

test.skipIf(harness)("a silent /UPDATE setup relaunches once", () => {
  expect(launchesFor(["/SILENTMODE", "/UPDATE"])).toEqual(["--after-update"]);
});

test.skipIf(harness)("a GUI /UPDATE never adds a Finish-page launch to the automatic one", () => {
  expect(launchesFor(["/UPDATE", "/FINISHRUN"])).toEqual(["--after-update"]);
});

test.skipIf(harness)("a fresh setup keeps its existing launch choices", () => {
  expect(launchesFor(["/FINISHRUN"])).toEqual([""]);
  expect(launchesFor(["/SILENTMODE"])).toEqual([]);
  expect(launchesFor([])).toEqual([]);
  expect(launchesFor(["/P", "/R", "/ARGS", "--focus"])).toEqual(["--focus"]);
});
