import { describe, expect, it } from "bun:test";
import { readFileSync } from "node:fs";
import { BLOCKLISTS, blocklistBackendId } from "./features";

const NETWORK_SCRIPTS = "src-tauri/commander-free/scripts/modules/network/";
const data = readFileSync(`${NETWORK_SCRIPTS}blocklists-data.ps1`, "utf8");
const hostsScript = readFileSync(`${NETWORK_SCRIPTS}hosts.ps1`, "utf8");

const dataNames = [...data.matchAll(/^\s*'([a-z-]+)'\s*=\s*@'\s*$/gm)].map((m) => m[1]);
const hostsNames = [
  ...hostsScript.match(/function Get-HostsBlocklistNames \{\s*return @\(([^)]*)\)/)![1].matchAll(/'([a-z-]+)'/g),
].map((m) => m[1]);

describe("hosts blocklists", () => {
  const ids = BLOCKLISTS.map(blocklistBackendId).sort();

  it("the UI registry, the PowerShell name list and the data file name the same lists", () => {
    expect([...hostsNames].sort()).toEqual(ids);
    expect([...dataNames].sort()).toEqual(ids);
  });

  it("the social media list holds consumer networks and none of the business services the owner excluded", () => {
    const body = data.split(/^\s*'social-media'\s*=\s*@'\s*$/m)[1].split(/^'@/m)[0];
    const hosts = body
      .split(/\r?\n/)
      .map((line) => line.trim().split(/\s+/)[1])
      .filter(Boolean);
    for (const wanted of ["facebook.com", "www.instagram.com", "www.tiktok.com", "x.com", "twitter.com", "www.snapchat.com", "www.pinterest.com", "www.reddit.com"]) {
      expect(hosts).toContain(wanted);
    }
    const excluded = /(youtube|ytimg|googlevideo|linkedin|whatsapp|messenger|google|microsoft|graph\.facebook|connect\.facebook|fbcdn|discord|telegram)/;
    expect(hosts.filter((host) => excluded.test(host))).toEqual([]);
    expect(new Set(hosts).size).toBe(hosts.length);
  });
});
