import { useEffect, useState, useCallback, useMemo, useRef, useDeferredValue } from "react";
import { Button, Tag, Spinner, InputGroup, Switch } from "@/components/ui/bp";
import SectionCard from "../../shared/SectionCard";
import { executeBackendCommand } from "../../../hooks/useBackend";
import { showSuccess, showError } from "../../../utils/toast";
import "./ScheduledTasksManager.css";
import { filterTasks } from "./managerFilters";
import { ScheduledTaskRowItem, type ScheduledTask } from "./ScheduledTaskRowItem";
import { AnimatedList, staggerDelay } from "../../shared/AnimatedList";
import { useAppConfirm } from "../../shared/AppConfirmDialog";

export default function ScheduledTasksManager({ embedded = false, scanKey = 0 }: { embedded?: boolean; scanKey?: number }) {
    const requestConfirm = useAppConfirm();
    // Latest confirm fn, so handleDelete stays stable for memoized rows without going stale.
    const requestConfirmRef = useRef(requestConfirm);
    useEffect(() => { requestConfirmRef.current = requestConfirm; }, [requestConfirm]);
    // Collapsed by default + lazy fetch — see StartupManager comment.
    const [isOpen, setIsOpen] = useState(false);
    const [tasks, setTasks] = useState<ScheduledTask[]>([]);
    const [loading, setLoading] = useState(false);
    const [pending, setPending] = useState<Set<string>>(new Set());
    const [filter, setFilter] = useState("");
    const deferredFilter = useDeferredValue(filter);
    const [showMicrosoft, setShowMicrosoft] = useState(false);
    const embeddedScanKey = useRef<number | undefined>(undefined);

    const refresh = useCallback(async () => {
        setLoading(true);
        const res = await executeBackendCommand<ScheduledTask[]>("Get-AllScheduledTasks");
        setLoading(false);
        if (res.success && Array.isArray(res.data)) {
            setTasks(res.data);
        } else if (!res.success) {
            showError(res.error || "Failed to load scheduled tasks");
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
        if (isOpen && tasks.length === 0 && !loading) void refresh();
    }, [embedded, isOpen, loading, refresh, scanKey, tasks.length]);

    const callAction = useCallback(async (cmd: string, t: ScheduledTask, verb: string) => {
        const key = t.Path + t.Name;
        setPending(prev => new Set(prev).add(key));
        const res = await executeBackendCommand<{ success?: boolean; message?: string }>(cmd, {
            Path: t.Path,
            Name: t.Name,
        });
        setPending(prev => { const n = new Set(prev); n.delete(key); return n; });
        if (res.success && res.data?.success !== false) {
            showSuccess(`${verb} ${t.Name}`);
            refresh();
        } else {
            showError(res.error || res.data?.message || `Failed to ${verb.toLowerCase()} ${t.Name}`);
        }
    }, [refresh]);

    const handleAction = useCallback((cmd: string, t: ScheduledTask, verb: string) => { void callAction(cmd, t, verb); }, [callAction]);

    const handleDelete = useCallback(async (t: ScheduledTask) => {
        const accepted = await requestConfirmRef.current({
            title: "Delete scheduled task?",
            description: `Permanently delete “${t.Name}” at ${t.Path}? This cannot be undone.`,
            confirmLabel: "Delete task",
        });
        if (accepted) await callAction("Remove-ScheduledTaskByPath", t, "Removed");
    }, [callAction]);

    const filtered = useMemo(
        () => filterTasks(tasks, deferredFilter, showMicrosoft),
        [tasks, deferredFilter, showMicrosoft],
    );

    const headerRight = (
        <>
            <span className="system-manager-caption">Scheduled jobs, Task Scheduler path, vendor signal, run state, and actions.</span>
            <div className="system-manager-actions">
                <Tag minimal>{`${filtered.length}/${tasks.length}`}</Tag>
                {!embedded && <Button minimal icon="refresh" aria-label="Refresh scheduled tasks" onClick={(e) => { e.stopPropagation(); refresh(); }} loading={loading} />}
            </div>
        </>
    );

    const body = (
        <>
            <div className="scheduled-tasks-manager__toolbar">
                <InputGroup
                    aria-label="Search scheduled tasks"
                    placeholder="Search by name / path..."
                    leftIcon="search"
                    value={filter}
                    onChange={e => setFilter(e.currentTarget.value)}
                    fill
                    className="scheduled-tasks-manager__filter"
                />
                <Switch
                    checked={showMicrosoft}
                    label="Show Microsoft tasks"
                    onChange={() => setShowMicrosoft(v => !v)}
                    className="scheduled-tasks-manager__switch"
                />
            </div>
            <div className="scheduled-tasks-manager__table-head">
                <span>Task / path / schedule details</span>
                <span>State</span>
                <span>Actions: Run now · Disable/Enable schedule · Delete permanently</span>
            </div>
            <AnimatedList className="scheduled-tasks-manager__list">
                {loading && tasks.length === 0 && <Spinner size={20} />}
                {!loading && filtered.length === 0 && (
                    <div style={{ color: "var(--color-text-muted)", padding: 12, fontSize: 12 }}>No tasks match.</div>
                )}
                {filtered.map((t, idx) => {
                    const key = t.Path + t.Name;
                    return (
                        <ScheduledTaskRowItem
                            key={key}
                            task={t}
                            isPending={pending.has(key)}
                            entranceDelay={staggerDelay(idx)}
                            onAction={handleAction}
                            onDelete={handleDelete}
                        />
                    );
                })}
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
            title="Scheduled Tasks"
            icon="time"
            collapsible
            isOpen={isOpen}
            onToggle={() => setIsOpen(v => !v)}
            headerRight={headerRight}
        >
            {body}
        </SectionCard>
    );
}
