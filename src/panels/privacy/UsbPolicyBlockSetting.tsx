import { Button, Switch, Tag } from "@/components/ui/bp";
import { useAppConfirm } from "../../components/shared/AppConfirmDialog";
import { useAppState } from "../../context/AppContext";
import useUsbPolicyBlock from "../../hooks/useUsbPolicyBlock";
import { adminRefuses, describeUsbPolicyBlock } from "../../lib/usbPolicyBlock";

interface UsbPolicyBlockSettingProps {
  hasPaid: boolean;
  proInstalled: boolean;
  armed: boolean;
}

export default function UsbPolicyBlockSetting({ hasPaid, proInstalled, armed }: UsbPolicyBlockSettingProps) {
  const { appSettings, refreshSettings } = useAppState();
  const requestConfirm = useAppConfirm();
  const { status, readError, error, note, lock, busy, change } = useUsbPolicyBlock(
    hasPaid,
    proInstalled,
    refreshSettings,
  );

  const saved = appSettings?.ideal?.privacy?.usbSecurity?.policyBlockEnabled === true;
  const managedPaths = appSettings?.policy?.lockedPaths ?? [];
  const view = describeUsbPolicyBlock({
    status,
    readError,
    saved,
    hasPaid,
    proInstalled,
    armed,
    adminRefusesOn: adminRefuses(true, lock, managedPaths, saved),
    adminRefusesOff: adminRefuses(false, lock, managedPaths, saved),
  });
  const blockedReason = view.on ? view.cannotTurnOff : view.cannotTurnOn;

  const toggle = async (on: boolean) => {
    if (on) {
      const accepted = await requestConfirm({
        title: "Block every removable disk on this PC?",
        description: "Experimental: not yet tested with real devices. Windows is asked to deny reading and writing removable disks for all users, trusted drives included. Encrypted volumes mounted as removable drives may be blocked too.",
        confirmLabel: "Block removable disks",
      });
      if (!accepted) return;
    }
    await change(on);
  };

  return (
    <details className="rounded-md border border-white/10 p-3">
      <summary className="cursor-pointer text-sm font-semibold">Windows policy blocking (experimental)</summary>
      <div className="mt-3 flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-3">
          <Switch
            checked={view.on}
            disabled={busy || blockedReason !== null}
            onChange={(event) => void toggle((event.target as HTMLInputElement).checked)}
            label="Also block removable storage by Windows policy"
          />
          <Tag minimal intent={view.tone}>{view.state}</Tag>
          {view.offerLift && (
            <Button small minimal onClick={() => void change(false)} disabled={busy}>Lift the block</Button>
          )}
        </div>
        <div className="text-xs opacity-60">
          Experimental: not yet tested with real devices. Off by default. Windows denies removable disks to every user, so it cannot be used together with the USB allow-list. Keyboards and mice are not targeted. Whether a drive that is already plugged in loses access straight away is not verified. Turning USB Protection off also turns this off.
        </div>
        {blockedReason && <div role="status" className="text-xs opacity-75">{blockedReason}</div>}
        {note && <div role="status" className={`text-xs ${note.warn ? "text-[var(--color-warning)]" : "opacity-75"}`}>{note.text}</div>}
        {error && <div role="alert" className="text-xs text-[var(--color-danger)]">{error}</div>}
      </div>
    </details>
  );
}
