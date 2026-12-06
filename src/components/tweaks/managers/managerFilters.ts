import { enabledRowsFirst } from "./systemManagerSort";

export interface FilterableService {
    Name: string;
    DisplayName: string;
    Description: string | null;
    StartMode: string;
    Recommended: string | null;
}

export interface FilterableTask {
    Name: string;
    Path: string;
    State: string;
    Description: string | null;
    IsMicrosoft: boolean;
}

export function filterServices<T extends FilterableService>(rows: readonly T[], filter: string, onlyRecommended: boolean): T[] {
    const q = filter.trim().toLowerCase();
    const matches = rows.filter(r => {
        if (onlyRecommended && !r.Recommended) return false;
        if (!q) return true;
        return (r.DisplayName || "").toLowerCase().includes(q)
            || r.Name.toLowerCase().includes(q)
            || (r.Description || "").toLowerCase().includes(q);
    });
    return enabledRowsFirst(matches, svc => svc.StartMode !== "Disabled");
}

export function filterTasks<T extends FilterableTask>(rows: readonly T[], filter: string, showMicrosoft: boolean): T[] {
    const q = filter.trim().toLowerCase();
    const matches = rows.filter(t => {
        if (!showMicrosoft && t.IsMicrosoft) return false;
        if (!q) return true;
        return t.Name.toLowerCase().includes(q)
            || t.Path.toLowerCase().includes(q)
            || (t.Description || "").toLowerCase().includes(q);
    });
    return enabledRowsFirst(matches, task => task.State !== "Disabled");
}

// Rows only use entranceDelay on mount, so an index shift from filtering must not re-render them.
export function sameRowProps<P extends { entranceDelay: number }>(a: P, b: P): boolean {
    const keys = Object.keys(a) as (keyof P)[];
    return keys.length === Object.keys(b).length
        && keys.every(k => k === "entranceDelay" || Object.is(a[k], b[k]));
}
