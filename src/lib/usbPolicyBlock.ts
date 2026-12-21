// What the "block removable storage by Windows policy" switch may say and do.
// The sidecar holds the setting and reads Windows back; the saved preference is
// only a stand-in for the times it cannot be asked.
export const USB_POLICY_BLOCK_SETTING = "privacy.usbSecurity.policyBlockEnabled";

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

export interface UsbPolicyBlockInput {
  status: UsbPolicyBlockStatus | null;
  readError: string | null;
  saved: boolean;
  hasPaid: boolean;
  proInstalled: boolean;
  armed: boolean;
  adminLocked: boolean;
}

export interface UsbPolicyBlockView {
  on: boolean;
  state: string;
  tone: "success" | "warning" | "none";
  /** Why the switch cannot be turned on, or `null` when it can. */
  cannotTurnOn: string | null;
  cannotTurnOff: string | null;
  /** The setting cannot be read, so offer to lift a block that may be in place. */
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

function turnOnRefusal(input: UsbPolicyBlockInput): string | null {
  if (!input.proInstalled) return "Install WinCommander Pro to use this.";
  if (!input.hasPaid) return "Needs an active WinCommander Pro licence.";
  if (input.adminLocked) return "Managed by your administrator.";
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
    : input.adminLocked && input.hasPaid
      ? "Managed by your administrator."
      : null;
  return {
    on,
    ...windowsState(input, on),
    cannotTurnOn: turnOnRefusal(input),
    cannotTurnOff,
    offerLift: input.proInstalled && !on && !input.status && (!input.hasPaid || input.readError !== null),
  };
}

export type SavePolicyBlockPreference = (patch: {
  ideal: { privacy: { usbSecurity: { policyBlockEnabled: boolean } } };
}) => Promise<void>;

export function savePolicyBlockPreference(save: SavePolicyBlockPreference, on: boolean): Promise<void> {
  return save({ ideal: { privacy: { usbSecurity: { policyBlockEnabled: on } } } });
}
