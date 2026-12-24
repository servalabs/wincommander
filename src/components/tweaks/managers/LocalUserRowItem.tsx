import { memo } from "react";
import { Tag, Switch, Icon, type Intent } from "@/components/ui/bp";
import { AnimatedTableRow } from "../../shared/AnimatedList";
import type { LocalLoginUser } from "./localUsersManagerUtils";
import { sameRowProps } from "./managerFilters";

export function disabledReason(user: LocalLoginUser): string | null {
    if (user.hiddenFromLogin) return null;
    if (user.currentUser) return "The currently signed-in account cannot be hidden here.";
    if (user.builtIn) return "Built-in Windows accounts cannot be hidden here.";
    return null;
}

// Single row-status color, checked in this order so a hidden-but-enabled
// user doesn't show two tags fighting for attention (a green "Enabled" next
// to a blue "Hidden"): hidden beats current-user beats enabled beats offline.
function userStatus(user: LocalLoginUser): { intent: Intent; label: string } {
    if (user.hiddenFromLogin) return { intent: "danger", label: "Hidden" };
    if (user.currentUser) return { intent: "success", label: "Current" };
    if (user.enabled) return { intent: "success", label: "Active" };
    return { intent: "none", label: "Disabled" };
}

interface LocalUserRowItemProps {
    user: LocalLoginUser;
    isPending: boolean;
    entranceDelay: number;
    onToggle: (user: LocalLoginUser, hidden: boolean) => void;
}

function LocalUserRowItemImpl({ user, isPending, entranceDelay, onToggle }: LocalUserRowItemProps) {
    const reason = disabledReason(user);
    const canToggle = !isPending && !reason;
    const status = userStatus(user);
    return (
        <AnimatedTableRow noLayout entranceDelay={entranceDelay}>
            <div className={`system-manager-row system-manager-row--local-user${user.enabled ? "" : " is-disabled"}`}>
                <div className="system-manager-identity">
                    <div className="system-manager-identity__title">
                        <Icon icon={user.builtIn ? "shield" : "user"} size={13} />
                        <span className="system-manager-identity__name">{user.name}</span>
                        {user.fullName && <span className="system-manager-identity__muted">{user.fullName}</span>}
                    </div>
                    {(user.description || user.sid) && (
                        <div className="system-manager-identity__detail">
                            {user.description || user.sid}
                        </div>
                    )}
                </div>
                <Tag minimal intent={status.intent}>
                    {status.label}
                </Tag>
                <div className="system-manager-local-user__toggle" title={reason || undefined}>
                    {user.builtIn && (
                        <Tag minimal intent="none">
                            Built-in
                        </Tag>
                    )}
                    <Switch
                        checked={user.hiddenFromLogin}
                        disabled={!canToggle}
                        onChange={e => onToggle(user, e.currentTarget.checked)}
                        label="Hide from login"
                        aria-label={`Hide ${user.name} from login`}
                    />
                </div>
            </div>
        </AnimatedTableRow>
    );
}

export const LocalUserRowItem = memo(LocalUserRowItemImpl, sameRowProps);
