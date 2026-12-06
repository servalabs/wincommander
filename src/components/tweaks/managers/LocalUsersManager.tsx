import { useEffect, useState, useCallback, useMemo, useRef, useDeferredValue } from "react";
import { Button, Tag, Spinner, InputGroup } from "@/components/ui/bp";
import SectionCard from "../../shared/SectionCard";
import { executeBackendCommand } from "../../../hooks/useBackend";
import { showSuccess, showError } from "../../../utils/toast";
import { AnimatedList, staggerDelay } from "../../shared/AnimatedList";
import { LocalUserRowItem, disabledReason } from "./LocalUserRowItem";
import { filterAndOrderLocalUsers, type LocalLoginUser } from "./localUsersManagerUtils";
import "./SystemManagers.css";

function normalizeLocalUsers(data: unknown): LocalLoginUser[] {
    if (!data) return [];
    if (Array.isArray(data)) return data as LocalLoginUser[];
    if (typeof data === "object") return [data as LocalLoginUser];
    return [];
}

export default function LocalUsersManager({ embedded = false, scanKey = 0 }: { embedded?: boolean; scanKey?: number }) {
    const [isOpen, setIsOpen] = useState(false);
    const [rows, setRows] = useState<LocalLoginUser[]>([]);
    const [loading, setLoading] = useState(false);
    const [pending, setPending] = useState<Set<string>>(new Set());
    const [filter, setFilter] = useState("");
    const deferredFilter = useDeferredValue(filter);
    const embeddedScanKey = useRef<number | undefined>(undefined);

    const refresh = useCallback(async () => {
        setLoading(true);
        const res = await executeBackendCommand<LocalLoginUser[] | LocalLoginUser>("Get-LocalLoginUsers");
        setLoading(false);
        if (res.success) {
            setRows(normalizeLocalUsers(res.data));
        } else {
            showError(res.error || "Failed to load local users");
        }
    }, []);

    useEffect(() => {
        if (embedded) {
            if (embeddedScanKey.current !== scanKey) {
                embeddedScanKey.current = scanKey;
                void refresh();
            }
            return;
        }
        if (isOpen && rows.length === 0 && !loading) void refresh();
    }, [embedded, isOpen, loading, refresh, rows.length, scanKey]);

    const handleToggle = useCallback(async (user: LocalLoginUser, hidden: boolean) => {
        const reason = hidden ? disabledReason(user) : null;
        if (reason) {
            showError(reason);
            return;
        }

        setPending(prev => new Set(prev).add(user.name));
        const res = await executeBackendCommand<LocalLoginUser>("Set-LocalLoginUserHidden", {
            Name: user.name,
            Hidden: hidden,
        });
        setPending(prev => {
            const next = new Set(prev);
            next.delete(user.name);
            return next;
        });

        if (res.success && res.data) {
            setRows(prev => prev.map(row => row.name === user.name ? res.data as LocalLoginUser : row));
            showSuccess(`${user.name} is now ${hidden ? "hidden from" : "visible on"} the Windows login screen.`);
        } else {
            showError(res.error || `Failed to update ${user.name}`);
            refresh();
        }
    }, [refresh]);

    const filtered = useMemo(
        () => filterAndOrderLocalUsers(rows, deferredFilter),
        [rows, deferredFilter],
    );

    const hiddenCount = useMemo(
        () => rows.filter(row => row.hiddenFromLogin).length,
        [rows],
    );

    const headerRight = (
        <>
            <span className="system-manager-caption">Local Windows accounts and welcome-screen visibility.</span>
            <div className="system-manager-actions">
                <Tag minimal>{`${rows.length} users`}</Tag>
                <Tag minimal intent={hiddenCount > 0 ? "primary" : "none"}>{`${hiddenCount} hidden`}</Tag>
                {!embedded && <Button minimal icon="refresh" onClick={(e) => { e.stopPropagation(); refresh(); }} loading={loading} />}
            </div>
        </>
    );

    const body = (
        <>
            <InputGroup
                aria-label="Search local users"
                placeholder="Search local users..."
                leftIcon="search"
                value={filter}
                onChange={e => setFilter(e.currentTarget.value)}
                className="system-manager-filter"
            />
            <AnimatedList className="system-manager-list system-manager-list--local-users">
                {loading && rows.length === 0 && <Spinner size={20} />}
                {!loading && filtered.length === 0 && (
                    <div className="system-manager-empty">No local users match.</div>
                )}
                {filtered.map((user, idx) => (
                    <LocalUserRowItem
                        key={user.sid || user.name}
                        user={user}
                        isPending={pending.has(user.name)}
                        entranceDelay={staggerDelay(idx)}
                        onToggle={handleToggle}
                    />
                ))}
            </AnimatedList>
        </>
    );

    if (embedded) {
        return (
            <div className="system-manager-embedded">
                <div className="system-manager-embedded__meta">{headerRight}</div>
                {body}
            </div>
        );
    }

    return (
        <SectionCard
            title="Local Users"
            icon="people"
            collapsible
            isOpen={isOpen}
            onToggle={() => setIsOpen(v => !v)}
            headerRight={headerRight}
        >
            {body}
        </SectionCard>
    );
}
