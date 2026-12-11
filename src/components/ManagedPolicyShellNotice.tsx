// The "managed by your organisation" notice, shown above every page. It used to live only in Secret
// Settings, which the staff profile hides, so the people it is for never saw it.
import ManagedPolicyBanner from "./shared/ManagedPolicyBanner";

export default function ManagedPolicyShellNotice() {
  return <ManagedPolicyBanner style={{ margin: "8px 12px 0", flexShrink: 0 }} />;
}
