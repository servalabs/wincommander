import { memo } from "react";
import { Button, Tag, Icon } from "@/components/ui/bp";
import { AnimatedTableRow } from "../../shared/AnimatedList";
import { sameRowProps } from "./managerFilters";

export interface ScheduledTask {
    Name: string;
    Path: string;
    State: string;
    Description: string | null;
    Author: string | null;
    IsMicrosoft: boolean;
    LastRunTime: string | null;
    NextRunTime: string | null;
    LastResult: number | null;
}

function hasTaskAuthor(author: string | null): author is string {
    const normalized = author?.trim();
    return Boolean(normalized && normalized !== "\\");
}

function hasTaskPath(path: string): boolean {
    return path.trim().length > 0 && path.trim() !== "\\";
}

interface ScheduledTaskRowItemProps {
    task: ScheduledTask;
    isPending: boolean;
    entranceDelay: number;
    onAction: (cmd: string, task: ScheduledTask, verb: string) => void;
    onDelete: (task: ScheduledTask) => void;
}

function ScheduledTaskRowItemImpl({ task: t, isPending, entranceDelay, onAction, onDelete }: ScheduledTaskRowItemProps) {
    const disabled = t.State === "Disabled";
    return (
        <AnimatedTableRow noLayout entranceDelay={entranceDelay}>
            <div
                className="scheduled-tasks-manager__row"
                style={{
                    // opacity dims disabled rows — no height/left/width change
                    opacity: disabled ? 0.6 : 1,
                    transition: "opacity var(--dur-normal) var(--ease)",
                }}
            >
                <div className="scheduled-tasks-manager__task">
                    <div className="scheduled-tasks-manager__name">
                        <span className="scheduled-tasks-manager__name-text">{t.Name}</span>
                        {t.IsMicrosoft && <Icon icon="symbol-square" size={10} title="Microsoft-shipped task" />}
                        {(hasTaskPath(t.Path) || hasTaskAuthor(t.Author)) && <span className="scheduled-tasks-manager__meta">
                            {hasTaskPath(t.Path) && <span className="scheduled-tasks-manager__path" title={t.Path}>{t.Path}</span>}
                            {hasTaskAuthor(t.Author) && <span className="scheduled-tasks-manager__author" title={t.Author}>{t.Author}</span>}
                        </span>}
                    </div>
                    {(t.Description || t.LastRunTime || t.NextRunTime) && (
                        <div className="scheduled-tasks-manager__detail">
                            {t.Description && <span>{t.Description}</span>}
                            {t.LastRunTime && <span>Last: {t.LastRunTime}</span>}
                            {t.NextRunTime && <span>Next: {t.NextRunTime}</span>}
                        </div>
                    )}
                </div>
                <Tag className="scheduled-tasks-manager__state" minimal intent={disabled ? "none" : "primary"}>{t.State}</Tag>
                <div className="scheduled-tasks-manager__actions">
                    <Button small icon="play" disabled={disabled} loading={isPending} aria-label={`Run ${t.Name}`}
                        onClick={() => onAction("Start-ScheduledTaskByPath", t, "Started")}>Run</Button>
                    <Button small icon={disabled ? "tick" : "disable"} intent={disabled ? "success" : "danger"} loading={isPending} aria-label={`${disabled ? "Enable" : "Disable"} ${t.Name}`}
                        onClick={() => onAction(disabled ? "Enable-ScheduledTaskByPath" : "Disable-ScheduledTaskByPath", t, disabled ? "Enabled" : "Disabled")}>
                        {disabled ? "Enable" : "Disable"}
                    </Button>
                    <Button small icon="trash" intent="danger" loading={isPending} aria-label={`Delete ${t.Name}`}
                        onClick={() => onDelete(t)}>Delete</Button>
                </div>
            </div>
        </AnimatedTableRow>
    );
}

export const ScheduledTaskRowItem = memo(ScheduledTaskRowItemImpl, sameRowProps);
