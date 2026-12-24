import { describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";

const root = decodeURIComponent(new URL("../../../", import.meta.url).pathname)
  .replace(/^\/([A-Za-z]:)/, "$1");
const sourcePath = `${root}/src-tauri/commander-free/src/usb_guard.rs`;
const source = readFileSync(sourcePath, "utf8").replace(/\r\n/g, "\n");

describe("USB Free/Pro security boundary", () => {
  test("Free retains only the neutral consumer timeline implementation", () => {
    for (const retired of [
      "usb_auto_sandbox.rs",
      "usb_hid_guard.rs",
      "usb_metering.rs",
      "usb_monitor.rs",
      "usb_policy.rs",
    ]) {
      expect(existsSync(`${root}/src-tauri/commander-free/src/${retired}`)).toBe(false);
    }
    expect(source).toContain("async fn basic_snapshot");
    expect(source).not.toContain("SetWindowsHookEx");
    expect(source).not.toContain("DiskReadBytesPersec");
    expect(source).not.toContain("score = 50");
  });

  test("advanced starts are paid but expiry can always stop them", () => {
    expect(source).toContain('dispatch_paid("start_usb_metering"');
    expect(source).toContain('dispatch_paid("start_usb_hid_guard"');
    expect(source).toContain('dispatch_paid("start_usb_autosandbox"');
    expect(source).toContain('"reconcile_usb_guard"');
    expect(source).toContain('dispatch_cleanup("stop_usb_metering")');
    expect(source).toContain('dispatch_cleanup("stop_usb_hid_guard")');
    expect(source).toContain('dispatch_cleanup("stop_usb_autosandbox")');
    expect(source).toContain('dispatch_paid(\n        "begin_usb_hid_visual_challenge"');
    expect(source).toContain('dispatch_paid(\n        "submit_usb_hid_visual_challenge_digit"');
    expect(source).toContain('dispatch_cleanup("stop_usb_hid_approval_gate")');
  });

  test("the policy block turns on paid and turns off without a licence", () => {
    const slice = source.slice(source.indexOf("fn refuse_locked_policy_block"), source.indexOf("pub async fn block_usb_device"));
    expect(slice).toContain('dispatch_paid(\n        "set_usb_policy_block"');
    expect(slice).toContain('return stop_usb_policy_block().await;');
    expect(slice).toContain('dispatch_cleanup("stop_usb_policy_block")');
    expect(slice).toContain('dispatch_paid("usb_policy_block_status"');
    // Free forwards only: no registry work of its own.
    expect(slice).not.toContain("RemovableStorageDevices");
  });

  test("Free only transports the Pro-owned visual challenge", () => {
    const approvalSlice = source.slice(source.indexOf("begin_usb_hid_visual_challenge"));
    expect(approvalSlice).toContain('"challengeId": challenge_id');
    expect(approvalSlice).toContain('"step": step, "digit": digit');
    expect(approvalSlice).not.toContain('"response": response');
    expect(approvalSlice).not.toContain('"instanceId": instance_id');
    expect(approvalSlice).not.toContain("SetWindowsHookEx");
  });
});
