import { memo } from "react";
import { Button, Tag, HTMLSelect } from "@/components/ui/bp";
import { AnimatedTableRow } from "../../shared/AnimatedList";
import { sameRowProps } from "./managerFilters";

export interface ServiceRow {
    Name: string;
    DisplayName: string;
    Description: string | null;
    StartMode: string;             // "Auto" | "Manual" | "Disabled" | ...
    State: string;                  // "Running" | "Stopped" | ...
    Status: string;
    CanPauseAndContinue: boolean;
    CanStop: boolean;
    Recommended: string | null;     // "Disabled" | "Manual" | ...
}

const START_MODES = ["Automatic", "AutomaticDelayedStart", "Manual", "Disabled"];

interface ServiceRowItemProps {
    svc: ServiceRow;
    isPending: boolean;
    busy: boolean;
    entranceDelay: number;
    onChange: (svc: ServiceRow, mode?: string) => void;
}

function ServiceRowItemImpl({ svc, isPending, busy, entranceDelay, onChange }: ServiceRowItemProps) {
    return (
        <AnimatedTableRow noLayout entranceDelay={entranceDelay}>
            <div
                className="system-manager-row system-manager-row--service"
                style={{
                    // opacity dims disabled rows — compositor-only, no reflow
                    opacity: svc.StartMode === "Disabled" ? 0.55 : 1,
                    transition: "opacity var(--dur-normal) var(--ease)",
                }}
            >
                <div style={{ minWidth: 0 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                        <span style={{ fontWeight: 600, fontSize: 12, minWidth: 0, overflowWrap: "anywhere" }}>{svc.DisplayName || svc.Name}</span>
                        <span style={{ fontSize: 10, color: "var(--color-text-muted)", minWidth: 0, overflowWrap: "anywhere" }}>· {svc.Name}</span>
                    </div>
                    {svc.Description && (
                        <div style={{ fontSize: 10, color: "var(--color-text-muted)", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>
                            {svc.Description}
                        </div>
                    )}
                </div>
                <Tag minimal intent={svc.State === "Running" ? "success" : "none"}>{svc.State}</Tag>
                <HTMLSelect
                    aria-label={`Startup mode for ${svc.DisplayName}`}
                    value={svc.StartMode === "Auto" ? "Automatic" : svc.StartMode}
                    onChange={e => onChange(svc, e.currentTarget.value)}
                    disabled={isPending || busy}
                    options={START_MODES.map(m => ({ label: svc.Recommended === m ? `${m} ★` : m, value: m }))}
                    fill
                />
                <Button small loading={isPending} disabled={busy || (!svc.CanStop && svc.State === "Running")}
                    aria-label={`${svc.State === "Running" ? "Stop" : "Start"} ${svc.DisplayName}`}
                    onClick={() => onChange(svc)}>
                    {svc.State === "Running" ? "Stop" : "Start"}
                </Button>
            </div>
        </AnimatedTableRow>
    );
}

export const ServiceRowItem = memo(ServiceRowItemImpl, sameRowProps);
