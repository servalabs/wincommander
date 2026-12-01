import { expect, test } from "bun:test";

const read = (path: string) => Bun.file(path).text();

test("the installer records an existing Pro image through an elevated, argument-free helper", async () => {
  const [hooks, main, record] = await Promise.all([
    read("src-tauri/commander-free/nsis/hooks.nsh"),
    read("src-tauri/commander-free/src/main.rs"),
    read("src-tauri/commander-free/src/pro_install/record.rs"),
  ]);

  const postInstall = hooks.slice(hooks.indexOf("!macro NSIS_HOOK_POSTINSTALL"));
  const start = postInstall.indexOf("--verify-pro-install");
  expect(start).toBeGreaterThan(0);
  // A failed or refused check is logged, never fatal to the install.
  expect(postInstall.slice(start, postInstall.indexOf("wc_no_pro_record:", start))).not.toContain("Abort");
  expect(main).toContain("run_verify_pro_install_if_requested");
  expect(record).toContain("args.len() != 1");
  expect(record).toContain("is_current_process_elevated");
});
