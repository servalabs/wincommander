import { existsSync } from "node:fs";
import { resolve } from "node:path";

// Fleet is a separate private repository; only the Fleet dev tools need it.
export const FLEET_WORKSPACE_ENV = "WINCOMMANDER_FLEET_WORKSPACE";

function hasFleetWorkspace(workspaceDir: string): boolean {
  return (
    existsSync(resolve(workspaceDir, "Cargo.toml")) &&
    existsSync(resolve(workspaceDir, "fleet-server", "Cargo.toml"))
  );
}

export function findFleetWorkspace(
  rootDir: string,
  env: NodeJS.ProcessEnv = process.env,
): string {
  const override = env[FLEET_WORKSPACE_ENV]?.trim();
  if (override) {
    const workspaceDir = resolve(rootDir, override);
    if (!hasFleetWorkspace(workspaceDir)) {
      throw new Error(
        `${FLEET_WORKSPACE_ENV} points to "${workspaceDir}", but it is not a Fleet workspace.`,
      );
    }
    return workspaceDir;
  }

  const sibling = resolve(rootDir, "..", "fleet");
  if (hasFleetWorkspace(sibling)) return sibling;

  throw new Error(
    `Set ${FLEET_WORKSPACE_ENV} or clone the private Fleet repository as ../fleet.`,
  );
}

export function getFleetManifestPath(
  rootDir: string,
  env: NodeJS.ProcessEnv = process.env,
): string {
  return resolve(findFleetWorkspace(rootDir, env), "Cargo.toml");
}
