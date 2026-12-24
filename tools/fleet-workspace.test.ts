import { afterEach, describe, expect, test } from "bun:test";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  findFleetWorkspace,
  FLEET_WORKSPACE_ENV,
  getFleetManifestPath,
} from "./fleet-workspace";

const tempDirs: string[] = [];

function createSandbox() {
  const sandboxDir = mkdtempSync(join(tmpdir(), "wincommander-fleet-workspace-"));
  const rootDir = join(sandboxDir, "wincommander");
  mkdirSync(rootDir, { recursive: true });
  tempDirs.push(sandboxDir);
  return { rootDir, sandboxDir };
}

function addWorkspace(sandboxDir: string, name: string): string {
  const workspaceDir = join(sandboxDir, name);
  mkdirSync(join(workspaceDir, "fleet-server"), { recursive: true });
  writeFileSync(join(workspaceDir, "Cargo.toml"), "[workspace]\n");
  writeFileSync(join(workspaceDir, "fleet-server", "Cargo.toml"), "[package]\n");
  return workspaceDir;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    rmSync(tempDirs.pop()!, { recursive: true, force: true });
  }
});

describe("findFleetWorkspace", () => {
  test("uses the fleet sibling", () => {
    const { rootDir, sandboxDir } = createSandbox();
    const workspaceDir = addWorkspace(sandboxDir, "fleet");

    expect(findFleetWorkspace(rootDir, {})).toBe(workspaceDir);
    expect(getFleetManifestPath(rootDir, {})).toBe(resolve(workspaceDir, "Cargo.toml"));
  });

  test("prefers the environment override over the sibling", () => {
    const { rootDir, sandboxDir } = createSandbox();
    addWorkspace(sandboxDir, "fleet");
    const override = addWorkspace(sandboxDir, "custom-fleet");

    expect(findFleetWorkspace(rootDir, { [FLEET_WORKSPACE_ENV]: "../custom-fleet" })).toBe(override);
  });

  test("rejects an override that is not a Fleet workspace", () => {
    const { rootDir, sandboxDir } = createSandbox();
    addWorkspace(sandboxDir, "fleet");

    expect(() => findFleetWorkspace(rootDir, { [FLEET_WORKSPACE_ENV]: "../missing" })).toThrow(
      "is not a Fleet workspace",
    );
  });

  test("says how to fix a missing checkout", () => {
    const { rootDir } = createSandbox();

    expect(() => findFleetWorkspace(rootDir, {})).toThrow(
      `Set ${FLEET_WORKSPACE_ENV} or clone the private Fleet repository as ../fleet.`,
    );
  });
});
