// Replaces the update controls on a managed PC: IT delivers updates, so staff are shown a fact, not a prompt.
import { Icon } from "@/components/ui/icon";
import { UPDATES_MANAGED_LABEL, UPDATES_MANAGED_DETAIL } from "../lib/rolloutPolicy";

export default function UpdatesManagedByIt() {
  return (
    <div className="updater-status" title={UPDATES_MANAGED_DETAIL} data-testid="updates-managed-by-it">
      <Icon icon="lock" size={12} />
      <span className="updater-status__label">{UPDATES_MANAGED_LABEL}</span>
    </div>
  );
}
