// What the "block removable storage by Windows policy" switch may say and do.
// The sidecar holds the setting and reads Windows back. The saved preference,
// written by the app's own commands, stands in when the sidecar cannot be asked.

export const USB_POLICY_BLOCK_SETTING = "ideal.privacy.usbSecurity.policyBlockEnabled";

export interface UsbPolicyBlockStatus {
  policyBlock: boolean;
  allowListInUse?: boolean;
  windows?: {
    ok?: boolean;
    active?: boolean | null;
    error?: string;
    detail?: { set_by_wincommander?: boolean | null };
  };
}

/** The registry policy lock on the setting, as `get_policy_lock` reports it. */
export interface UsbPolicyLock {
  locked?: boolean;
  confirmed?: boolean;
  value?: unknown;
}

/**
 * Whether an administrator refuses this change. A lock keeps a value (the forced
 * one, else the recorded one) and only a change away from it is refused. The
 * commands apply the same rule.
 */
export function adminRefuses(
  enabling: boolean,
  lock: UsbPolicyLock | null,
  managedPaths: readonly string[],
  recorded: boolean,
): boolean {
  if (lock?.confirmed === false) return true;
  const bare = (path: string) => path.replace(/^ideal\./, "");
  const setting = bare(USB_POLICY_BLOCK_SETTING);
  const managed = managedPaths.some((path) => {
    const locked = bare(path);
    return locked === "" || locked === "ideal" || setting === locked || setting.startsWith(`${locked}.`);
  });
  if (!managed && lock?.locked !== true) return false;
  return (typeof lock?.value === "boolean" ? lock.value : recorded) !== enabling;
}

export interface UsbPolicyBlockInput {
  status: UsbPolicyBlockStatus | null;
  readError: string | null;
  saved: boolean;
  hasPaid: boolean;
  proInstalled: boolean;
  armed: boolean;
  adminRefusesOn: boolean;
  adminRefusesOff: boolean;
}

export interface UsbPolicyBlockView {
  on: boolean;
  state: string;
  tone: "success" | "warning" | "none";
  /** Why the switch cannot be turned on, or `null` when it can. */
  cannotTurnOn: string | null;
  cannotTurnOff: string | null;
  /** The switch reads off but a block may be in place, so offer to lift it. */
  offerLift: boolean;
}

function windowsState(input: UsbPolicyBlockInput, on: boolean): Pick<UsbPolicyBlockView, "state" | "tone"> {
  const { status, hasPaid } = input;
  if (!status) {
    return { state: hasPaid ? "Windows state not read" : "Windows state not readable without a licence", tone: on ? "warning" : "none" };
  }
  const windows = status.windows;
  if (!windows?.ok || typeof windows.active !== "boolean") {
    return { state: "Windows state unknown", tone: "warning" };
  }
  if (on) {
    return windows.active
      ? { state: "Windows reports removable disks blocked", tone: "success" }
      : { state: "Turned on, but Windows does not report the block", tone: "warning" };
  }
  if (!windows.active) return { state: "Not blocked by this policy", tone: "none" };
  return windows.detail?.set_by_wincommander === false
    ? { state: "Blocked by a policy this switch did not set", tone: "warning" }
    : { state: "Off, but Windows still reports removable disks blocked", tone: "warning" };
}

// Arming is a panel rule like the other advanced controls, not a command check.
function turnOnRefusal(input: UsbPolicyBlockInput): string | null {
  if (!input.proInstalled) return "Install WinCommander Pro to use this.";
  if (!input.hasPaid) return "Needs an active WinCommander Pro licence.";
  if (input.adminRefusesOn) return "Managed by your administrator.";
  if (!input.status) return input.readError ?? "Its current state has not been read yet.";
  if (input.status.allowListInUse) {
    return "Clear the USB allow-list first. Windows cannot make an exception for a trusted drive.";
  }
  if (!input.armed) return "Arm USB Protection first.";
  return null;
}

export function describeUsbPolicyBlock(input: UsbPolicyBlockInput): UsbPolicyBlockView {
  const on = input.status ? input.status.policyBlock : input.saved;
  // Turning off never waits for a licence, an armed monitor or a readable state.
  const cannotTurnOff = !input.proInstalled
    ? "Install WinCommander Pro to change this."
    : input.adminRefusesOff && input.hasPaid
      ? "Managed by your administrator."
      : null;
  const unreadable = !input.status && (!input.hasPaid || input.readError !== null);
  // A turn-off that could not restore leaves Windows blocking with the setting off.
  const leftBehind = input.status?.windows?.active === true
    && input.status.windows.detail?.set_by_wincommander !== false;
  return {
    on,
    ...windowsState(input, on),
    cannotTurnOn: turnOnRefusal(input),
    cannotTurnOff,
    offerLift: !on && cannotTurnOff === null && (unreadable || leftBehind),
  };
}

export interface UsbPolicyBlockResult {
  active?: boolean | null;
  detail?: { note?: string };
}

/** What to say after a turn-off, in the app's own words except for a released policy. */
export function turnOffNote(result: UsbPolicyBlockResult | null, readable: boolean): { text: string; warn: boolean } | null {
  const note = result?.detail?.note;
  // The sidecar explains a policy it had to let go of; that text is for the user.
  if (note?.startsWith("WinCommander stopped")) return { text: note, warn: true };
  if (result?.active !== false) {
    return { text: "Turn-off accepted, but Windows may still be blocking removable disks.", warn: true };
  }
  // A readable state already shows the result.
  return readable ? null : { text: "Turned off. Windows no longer reports removable disks blocked.", warn: false };
}
