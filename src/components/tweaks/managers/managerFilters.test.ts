import { describe, expect, test } from "bun:test";
import { filterServices, filterTasks, sameRowProps } from "./managerFilters";

const svc = (Name: string, StartMode: string, Recommended: string | null = null, Description: string | null = null) =>
    ({ Name, DisplayName: Name.toUpperCase(), Description, StartMode, Recommended });

describe("filterServices", () => {
    const rows = [svc("a", "Disabled"), svc("b", "Auto", "Manual"), svc("c", "Manual", null, "Fax helper")];
    test("lists enabled services before disabled ones", () => {
        expect(filterServices(rows, "", false).map(r => r.Name)).toEqual(["b", "c", "a"]);
    });
    test("matches name, display name and description case-insensitively", () => {
        expect(filterServices(rows, "  FAX ", false).map(r => r.Name)).toEqual(["c"]);
        expect(filterServices(rows, "b", false).map(r => r.Name)).toEqual(["b"]);
    });
    test("recommended-only drops rows without a recommendation", () => {
        expect(filterServices(rows, "", true).map(r => r.Name)).toEqual(["b"]);
    });
});

describe("filterTasks", () => {
    const t = (Name: string, State: string, IsMicrosoft: boolean, Path = "\X\\") =>
        ({ Name, State, IsMicrosoft, Path, Description: null });
    const rows = [t("one", "Disabled", false), t("two", "Ready", true), t("three", "Ready", false, "\Vendor\\")];
    test("hides Microsoft tasks unless asked and orders enabled first", () => {
        expect(filterTasks(rows, "", false).map(r => r.Name)).toEqual(["three", "one"]);
        expect(filterTasks(rows, "", true).map(r => r.Name)).toEqual(["two", "three", "one"]);
    });
    test("matches the task path", () => {
        expect(filterTasks(rows, "vendor", false).map(r => r.Name)).toEqual(["three"]);
    });
});

describe("sameRowProps", () => {
    test("ignores entranceDelay but not other props", () => {
        expect(sameRowProps({ id: "a", entranceDelay: 0 }, { id: "a", entranceDelay: 0.2 })).toBe(true);
        expect(sameRowProps({ id: "a", entranceDelay: 0 }, { id: "b", entranceDelay: 0 })).toBe(false);
    });
});
