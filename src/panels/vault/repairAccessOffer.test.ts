import { expect, test } from "bun:test";
import { shouldOfferAccessRepair } from "./repairAccessOffer";
import type { VaultOwnerPolicyFragment } from "../fleet/vaultAccessTypes";

const denied = { errorCode: "VLT.ACL.CALLER_ACCESS_DENIED", containerPath: "D:\\Vaults\\a.hc", readOnly: false, administrator: true };
const fragment = (paths: string[]) => async () => ({
  schema_version: 1, policy_id: paths.length ? "p" : null, version: 1, expected_previous_version: 0,
  entries: paths.map(path => ({ entry: { id: path, container_path: path } })),
}) as unknown as VaultOwnerPolicyFragment;

test("offers repair only when no saved permission lists the container", async () => {
  expect(await shouldOfferAccessRepair(denied, fragment([]))).toBe("offer");
  expect(await shouldOfferAccessRepair(denied, fragment(["D:\\Vaults\\other.hc"]))).toBe("offer");
  expect(await shouldOfferAccessRepair(denied, fragment(["d:/vaults/A.hc"]))).toBe("listed");
  expect(await shouldOfferAccessRepair(denied, fragment(["\\\\?\\D:\\Vaults\\a.hc"]))).toBe("listed");
});

test("offers nothing for other failures, read-only mounts or an unreadable list", async () => {
  expect(await shouldOfferAccessRepair({ ...denied, errorCode: "VLT.UNLOCK.FAILED" }, fragment([]))).toBe("no");
  expect(await shouldOfferAccessRepair({ ...denied, readOnly: true }, fragment([]))).toBe("no");
  expect(await shouldOfferAccessRepair({ ...denied, administrator: false }, fragment([]))).toBe("no");
  expect(await shouldOfferAccessRepair(denied, async () => { throw new Error("unavailable"); })).toBe("no");
});
