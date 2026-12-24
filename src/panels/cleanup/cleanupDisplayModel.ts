import type { CleanupCategory } from "./cleanupCategories";

export type CleanupDisplayState = "scanning" | "not-scanned" | "unavailable" | "error" | "partial" | "limited" | "disabled" | "inconsistent" | "empty" | "found";
export type CleanupVerification = { status: "cleared" | "reduced" | "reset" | "unchanged" | "deferred" | "failed" | "limited" | "unverified"; verifiedAt?: string };
type RecordValue = Record<string, unknown>;
const object = (value: unknown): value is RecordValue => !!value && typeof value === "object" && !Array.isArray(value);

export function isClipboardHistoryOff(id: string, raw: unknown): boolean {
  return id === "clipboardHistory" && object(raw) && !raw.error && !["failed", "error"].includes(String(raw.status)) &&
    raw.clipboardHistoryDisabled === true && raw.historyReadStatus === "disabled";
}

export function hasLimitedCleanupCoverage(id: string, raw: unknown): boolean {
  return object(raw) && (raw.coverage === "limited" || (id === "srumData" && raw.historicalRecordsAvailable === false) || (id === "searchIndex" && typeof raw.coverage === "string" && raw.coverage.length > 0));
}

export function cleanupCoverageLimitation(id: string, raw: unknown, receiptIncomplete: boolean, receiptNote?: string): string | undefined {
  if (id === "wlanProfiles" && receiptIncomplete) return "Private or policy-managed profiles were excluded from cleanup.";
  // A clear that deliberately left items in place (protected or in use) says why in its receipt.
  if (receiptIncomplete && typeof receiptNote === "string" && receiptNote.trim()) return receiptNote.trim();
  if (!hasLimitedCleanupCoverage(id, raw)) return undefined;
  return object(raw) && typeof raw.coverageNote === "string" && raw.coverageNote.trim()
    ? raw.coverageNote.trim()
    : "The scan covers only part of this category.";
}

const SIMPLE_NAMES: Record<string, string> = {
  shellBags: "Folder history", usbHistory: "USB device history", dnsCache: "Web address cache",
  execCache: "App execution history", netDrives: "Saved network drives", rdpHistory: "Remote desktop history",
  jumpLists: "App recent and pinned items", prefetchFiles: "App startup history", shadowCopies: "Recovery snapshots",
  ntfsJournals: "Drive change journals", amcache: "App launch records", ntUserTraces: "Windows activity history",
  pcaDatabase: "App compatibility history", srumData: "Resource usage database", walFiles: "Temporary database files",
  webCache: "Browser data store", branchCache: "Shared download cache", eventTranscript: "Diagnostics history",
  rdpBitmapCache: "Remote desktop image cache", servicingLogs: "Windows update history logs", usageTraceLogs: "Device usage logs",
  wslData: "Linux data on Windows", dockerDesktopData: "Docker data", virtualMachineArtifacts: "Virtual machine data",
  inactiveUserProtectionMetadata: "Other users' encryption data", oneDriveMetadata: "OneDrive sync data",
  communicationCaches: "Chat and meeting app caches", gitActivity: "Git credentials and activity", sshState: "SSH connections and keys",
  neighborCache: "Nearby network devices", netbiosCache: "Local network name cache", geolocationCache: "Location cache",
  vpnPhonebooks: "Saved VPN connections", proxyCache: "Proxy connection settings", cloudPlaceholders: "Cloud sync placeholders",
  bitsQueue: "Background download queue", appLaunchHistory: "Programs launched", officeMru: "Office recent documents",
  embeddedWebCache: "In-app browser data", p2pUpdateCache: "Shared update cache", explorerSearchHistory: "File Explorer searches",
  searchPersonalization: "Search and typing history", unallocatedErase: "Erase free space", virtualMemory: "Memory files",
};

const SIMPLE_DESCRIPTIONS: Record<string, string> = {
  dnsCache: "Recently looked-up website and network addresses.", execCache: "Records Windows keeps when programs run.",
  prefetchFiles: "Files Windows uses to help apps start and records of recent starts.",
  shadowCopies: "Saved recovery snapshots that can help restore files.", ntfsJournals: "A record of changes made on a drive.",
  amcache: "Records Windows keeps about applications.", ntUserTraces: "Recent Run commands, typed paths and file picker history.",
  srumData: "The local resource usage database file; individual history records are not shown.",
  branchCache: "Copies of shared downloads stored on this device.", eventTranscript: "Windows diagnostics history.",
  wslData: "Linux distributions and their local storage.", dockerDesktopData: "Docker containers, images, storage and logs.",
  virtualMachineArtifacts: "Virtual machine snapshots, logs and settings.", inactiveUserProtectionMetadata: "Encryption data belonging to other Windows users.",
  gitActivity: "Saved Git credentials and repository activity.", sshState: "Saved SSH host information and agent state.",
  neighborCache: "Recently discovered devices and addresses on your network.", netbiosCache: "Names of devices recently found on your local network.",
  cloudPlaceholders: "Local placeholders used by cloud storage applications.", bitsQueue: "Windows background transfers and their queue files.",
  appLaunchHistory: "A Windows record of programs launched by users.", embeddedWebCache: "Browsing data stored inside other applications.",
  p2pUpdateCache: "Update files stored for sharing with other devices.",
};

export function cleanupDisplayDescription(category: Pick<CleanupCategory, "id" | "description">, mode: "simple" | "advanced"): string {
  if (category.id === "srumData") return SIMPLE_DESCRIPTIONS.srumData;
  return mode === "simple" ? (SIMPLE_DESCRIPTIONS[category.id] ?? category.description) : category.description;
}

const CLEAR_EXPLANATIONS: Record<string, string> = {
  wlanProfiles: "Forgets all-user Wi-Fi profiles on available adapters. Private and policy-managed profiles are excluded. You may need to reconnect and enter passwords again.",
  browserFootprints: "Removes browser data across supported browsers and profiles, including legacy Windows browser stores. The scan may not show every profile. This can sign you out and may remove saved passwords.",
  notepadState: "Removes temporary Notepad state, including unsaved tabs.",
  netDrives: "Removes saved network-drive connections. You may need to reconnect them.",
  eventLogs: "Clears Windows event records, including records used for troubleshooting or security review.",
  amcache: "Removes app launch records. Windows may create new records as programs run.",
  psHistory: "Removes saved terminal command history.",
  recentFiles: "Removes Windows recent-file shortcuts; it does not target the original files.",
  jumpLists: "Removes app recent and pinned-item lists.",
  printSpooler: "Removes temporary print queue files and may affect queued print jobs.",
  ntfsJournals: "Requests a reset of drive change journals. Apps that rely on them may need to rescan.",
  walFiles: "Removes temporary database files. Close affected apps first to reduce the risk of lost work.",
  webCache: "Removes cached web data and cookies, which can sign you out.",
  notificationDb: "Removes saved notification history.",
  rdpBitmapCache: "Removes cached images from remote desktop sessions.",
  officeMru: "Removes Office recent-document and trust records.",
  embeddedWebCache: "Removes browser data stored by apps and can sign you out.",
};

export function cleanupClearExplanation(category: Pick<CleanupCategory, "id" | "description" | "confirmMessage">, mode: "simple" | "advanced"): string {
  return CLEAR_EXPLANATIONS[category.id] ?? category.confirmMessage ?? `Requests removal of ${cleanupDisplayDescription(category, mode).replace(/[.]+$/, "").toLowerCase()}. Some items may return.`;
}

export function cleanupDisplayName(category: Pick<CleanupCategory, "id" | "label">, mode: "simple" | "advanced"): string {
  return mode === "simple" ? (SIMPLE_NAMES[category.id] ?? category.label) : category.label;
}

export function cleanupCountUnit(id: string, count: number): string {
  const units: Record<string, [string, string]> = {
    amcache: ["record", "records"], eventLogs: ["event record", "event records"],
    browserFootprints: ["browser", "browsers"], wlanProfiles: ["Wi-Fi profile", "Wi-Fi profiles"], clipboardHistory: ["clipboard item", "clipboard items"],
    psHistory: ["command line", "command lines"], srumData: ["database file", "database files"],
    appLaunchHistory: ["tracked program", "tracked programs"], ntfsJournals: ["active journal", "active journals"],
  };
  const [one, many] = units[id] ?? ["item", "items"];
  return count === 1 ? one : many;
}

/** The number of returned process rows, not a claim that enumeration was complete. */
export function observedProcessRows(id: string, raw: unknown): number | null {
  if (id !== "processIntel" || !object(raw) || raw.error || raw.status !== "partial" || raw.partial !== true || !Array.isArray(raw.processes)) return null;
  const seen = new Set<number>();
  for (const row of raw.processes) {
    if (!object(row) || !Number.isSafeInteger(row.pid) || (row.pid as number) <= 0 ||
        typeof row.name !== "string" || !row.name.trim() || seen.has(row.pid as number)) return null;
    seen.add(row.pid as number);
  }
  return seen.size;
}

/**
 * Process review reads whatever Windows allows. Protected system processes and
 * processes that exit mid-scan are normal, so a scan that returned rows is a
 * usable result with a warning-level note, never a failure. Returns the note,
 * or null when this is not a usable partial process scan.
 */
export function processReviewLimitedNote(id: string, raw: unknown): string | null {
  const observed = observedProcessRows(id, raw);
  if (!observed || !object(raw)) return null;
  const whole = (value: unknown) => typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : 0;
  const limited = Math.min(whole(raw.unavailableDetails), observed);
  const skipped = whole(raw.skippedProcesses);
  const head = limited > 0
    ? `${limited} of ${observed} ${observed === 1 ? "process has" : "processes have"} limited details`
    : "Some processes have limited details";
  const tail = skipped > 0 ? ` ${skipped} ${skipped === 1 ? "process" : "processes"} could not be listed.` : "";
  return `${head} (Windows protects some system processes; others may exit during the scan).${tail}`;
}

/** The collector's own explanation of why a Recycle Bin scan is incomplete, for cards that would otherwise say only "Scan incomplete". */
export function recycleBinPartialNote(id: string, raw: unknown): string | null {
  if (id !== 'recycleBin' || !object(raw) || raw.error === true || raw.partial !== true) return null;
  return typeof raw.message === 'string' && raw.message.trim() ? raw.message.trim() : null;
}

/** Count returned metadata rows without presenting them as a complete inventory. */
export function observedPartialRows(id: string, raw: unknown): number | null {
  if (!['wslData', 'credentialManager', 'gitActivity'].includes(id) || !object(raw) || raw.error || raw.status !== 'partial' || raw.partial !== true) return null;
  const rows = Array.isArray(raw.files) ? raw.files : raw.records;
  if (!Array.isArray(rows) || !rows.length || rows.some(row => !object(row))) return null;
  return rows.length;
}

export function cleanupVerificationText(receipt?: CleanupVerification): string {
  switch (receipt?.status) {
    case "cleared": return "A fresh scan found no remaining items.";
    case "reduced": return "A fresh scan found fewer items.";
    case "reset": return "The reset was verified.";
    case "unchanged": return "The fresh scan did not confirm a change.";
    case "deferred": return "The action is pending; verify after restart.";
    case "failed": return "The clear or verification failed.";
    case "limited": return "The fresh scan had limited coverage. See the scan details for what was checked.";
    case "unverified": return "The result could not be verified by a fresh scan.";
    default: return "No verification receipt reported.";
  }
}

export function deriveCleanupVerification(input: { id: string; before: number; result: CleanupDisplaySummary; backendSucceeded: boolean; deferred: boolean }): Exclude<CleanupVerification["status"], "reset"> {
  if (!input.backendSucceeded) return "failed";
  if (input.deferred) return "deferred";
  if (input.id === "ntfsJournals" || input.result.count === null || !["found", "empty"].includes(input.result.state)) return "unverified";
  if (input.result.count === 0) return "cleared";
  if (input.result.count < input.before) return "reduced";
  return "unchanged";
}

const AM_CACHE_NAMES: Record<string, string> = {
  InventoryApplication: "Applications", InventoryApplicationFile: "Application files",
  InventoryApplicationShortcut: "Shortcuts", InventoryDeviceContainer: "Devices",
  InventoryDriverBinary: "Drivers", Application: "Applications",
};
const USER_TRACE_NAMES: Record<string, string> = {
  RunMRU: "Run history", TypedPaths: "Typed folder paths", TypedURLs: "Typed web addresses", WordWheelQuery: "File Explorer searches",
};

export interface CleanupDisplaySummary {
  state: CleanupDisplayState;
  message: string;
  nextStep: string;
  count: number | null;
  sampleCount: number | null;
  categories: Array<{ label: string; count: number; samples: number | null }>;
  datasets: Array<{ label: string; rows: number }>;
  previewLimited: boolean;
  previewLimit: number | null;
}

export function summarizeCleanupGroups(count: number, groups: Array<{ count: number; items: string[]; rawData?: unknown }>, id?: string): CleanupDisplaySummary {
  const groupRecords = groups.map(group => object(group.rawData) && Array.isArray(group.rawData.records) ? group.rawData.records : null);
  const sampleCount = groupRecords.length > 0 && groupRecords.every(records => records !== null)
    ? groupRecords.reduce<number>((sum, records) => sum + (records?.length ?? 0), 0) : null;
  const base = { count: null, sampleCount, categories: [], datasets: [], previewLimited: false, previewLimit: null };
  if (!Number.isFinite(count) || count < 0 || groups.some(group => !Number.isFinite(group.count) || group.count < 0)) {
    return { ...base, state: "partial", message: "Account scan incomplete", nextStep: "Review account coverage and scan again." };
  }
  if (!groups.length) return { ...base, state: "unavailable", message: "Account details unavailable", nextStep: "Scan again to verify the result." };
  if (groups.reduce((sum, group) => sum + group.count, 0) !== count) return { ...base, state: "inconsistent", message: "Counts do not agree", nextStep: "Scan again before clearing." };
  if (count === 0 && groups.some(group => object(group.rawData) && group.rawData.coverage === "limited")) {
    if (id === "remoteAccessLogs" || id === "gameLauncherLogs") return { ...base, count, state: "empty", message: "No logs found in selected locations", nextStep: "Other products and custom locations were not checked." };
    if (["credentialManager", "gitActivity", "wslData"].includes(id ?? "")) return { ...base, count, state: "empty", message: "No records found in checked sources", nextStep: "Review Scan scope for the sources included." };
    if (id === "recycleBin") return { ...base, count, state: "empty", message: "No deleted items found", nextStep: "Other accounts' Recycle Bins were not checked." };
    return { ...base, count, state: "limited", message: "No items found in checked locations", nextStep: "" };
  }
  if (count === 0) return { ...base, count, state: "empty", message: "No items found", nextStep: "No action is needed from this scan." };
  return { ...base, count, state: "found", message: `${count} ${count === 1 ? "item" : "items"} reported`, nextStep: "Review the account breakdown before clearing." };
}

/** A display projection only. It never changes the scan data or authorizes an operation. */
export function summarizeCleanupResult(input: { id: string; count: number; items?: string[]; raw?: unknown; error?: string; loading?: boolean }): CleanupDisplaySummary {
  const raw = object(input.raw) ? input.raw : undefined;
  const groupedKey = input.id === "amcache" ? "entries" : input.id === "ntUserTraces" ? "sections" : null;
  // Per-account summaries use `records` instead of the current-user scan's
  // `sections`. They may contain either grouped sections or flat records.
  const accountRecords = raw && Array.isArray(raw.records) ? raw.records : undefined;
  const accountActivity = input.id === "ntUserTraces" && raw && !Array.isArray(raw.sections) && accountRecords !== undefined;
  const groupedValue = groupedKey && raw ? (accountActivity && accountRecords?.some(row => object(row) && Array.isArray(row.entries)) ? accountRecords : raw[groupedKey]) : undefined;
  const rows = Array.isArray(groupedValue) ? groupedValue.filter(object) : [];
  const categories = rows.map(row => ({
    label: input.id === "amcache"
      ? (typeof row.category === "string" ? (AM_CACHE_NAMES[row.category] ?? "Other record category") : "Other record category")
      : (typeof row.name === "string" ? (USER_TRACE_NAMES[row.name] ?? "Other activity") : "Other activity"),
    count: typeof row.count === "number" && Number.isInteger(row.count) && row.count >= 0 ? row.count : -1,
    samples: Array.isArray(input.id === "amcache" ? row.sample : row.entries) ? (input.id === "amcache" ? row.sample as unknown[] : row.entries as unknown[]).length : null,
  }));
  const datasetNames: Record<string, string> = { entries: "Entries", files: "Files", records: "Records", logs: "Log channels", sections: "Sections", devices: "Devices", journals: "Journals", browsers: "Browsers", profiles: "Profiles", copies: "Recovery copies", dumps: "Crash reports", databases: "Databases", processes: "Processes", paths: "Paths" };
  const datasets = raw ? Object.entries(datasetNames).flatMap(([key, label]) => Array.isArray(raw[key]) ? [{ label, rows: (raw[key] as unknown[]).length }] : []) : [];
  const previewKeys = input.id === "wlanProfiles" ? ["profiles"] : input.id === "browserFootprints" ? ["browsers"] : ["records", "entries", "files", "logs", "devices", "journals", "copies", "dumps", "databases", "processes", "historyItems"];
  const previewArrays = raw ? previewKeys.map(key => raw[key]).filter(Array.isArray) : [];
  const previewRows = previewArrays.find(rows => rows.length > 0) ?? previewArrays[0];
  const sampleCount = groupedKey
    ? (categories.length && categories.every(row => row.samples !== null) ? categories.reduce((sum, row) => sum + (row.samples ?? 0), 0) : null)
    : previewRows?.length ?? null;
  const previewLimit = typeof raw?.previewLimit === "number" && Number.isFinite(raw.previewLimit) && raw.previewLimit >= 0 ? raw.previewLimit : null;
  const base = { count: Number.isFinite(input.count) && input.count >= 0 ? input.count : null, sampleCount, categories, datasets, previewLimited: raw?.truncated === true, previewLimit };
  if (input.loading) return { ...base, state: "scanning", count: null, message: "Scan in progress", nextStep: "Wait for the scan to finish." };
  if (raw?.error === true || (typeof raw?.error === "string" && raw.error.length > 0) || raw?.status === "failed" || raw?.status === "error") return { ...base, state: "error", count: null, message: "Scan failed", nextStep: "Try scanning again or check access." };
  if (raw?.status === "unavailable") return { ...base, state: "unavailable", count: null, message: "Scan unavailable", nextStep: "Try again when the source is available." };
  if (isClipboardHistoryOff(input.id, raw)) return { ...base, state: "disabled", count: null, message: "Clipboard history is off", nextStep: "Previously stored items cannot be checked while history is off." };
  const processNote = processReviewLimitedNote(input.id, raw);
  if (processNote !== null) return { ...base, state: "found", count: observedProcessRows(input.id, raw), message: `${observedProcessRows(input.id, raw)} processes observed`, nextStep: processNote };
  if (raw?.partial === true || raw?.complete === false || raw?.status === "partial" || raw?.coverage === "partial" || raw?.accessDenied === true) {
    const observed = observedProcessRows(input.id, raw);
    const records = observedPartialRows(input.id, raw);
    const binNote = recycleBinPartialNote(input.id, raw);
    const missing = typeof raw?.unavailableDetails === "number" && Number.isInteger(raw.unavailableDetails) && raw.unavailableDetails >= 0 ? raw.unavailableDetails : null;
    return { ...base, state: "partial", count: null, message: observed !== null ? `${observed} ${observed === 1 ? "process" : "processes"} observed` : records !== null ? `${records} ${records === 1 ? "record" : "records"} observed` : "Scan incomplete", nextStep: observed === null ? binNote ?? "Review coverage and scan again." : missing !== null ? `${missing} listed ${missing === 1 ? "process has" : "processes have"} unavailable details; some processes may have exited during the scan.` : "Some process details or processes could not be checked." };
  }
  if (input.error) return { ...base, state: "error", count: null, message: "Scan failed", nextStep: "Try scanning again or check access." };
  if (input.count < 0 || !Number.isFinite(input.count)) return { ...base, state: "not-scanned", count: null, message: "Not scanned", nextStep: "Select Scan to check this item." };
  if (!raw) return { ...base, state: "unavailable", count: null, message: "Scan details unavailable", nextStep: "Scan again to verify the result." };
  if (input.id === "cellularHistory" && raw.noHardware === true && raw.status === "not_applicable" && input.count === 0 && Array.isArray(raw.files) && raw.files.length === 0) {
    // A PC without a cellular modem is a normal state: nothing to review, not a failed or partial scan.
    return { ...base, state: "empty", message: "Not applicable: no cellular adapter", nextStep: "This PC has no mobile broadband adapter, so there is no cellular connection history to review." };
  }
  if (input.id === "wlanProfiles" && raw.noHardware === true && raw.status === "not_applicable" && input.count === 0 && Array.isArray(raw.profiles) && raw.profiles.length === 0) {
    return { ...base, state: "empty", message: "Not applicable: Wi-Fi not in use", nextStep: "The Windows WLAN service is not running and no saved Wi-Fi networks exist on this PC, so there is nothing to review." };
  }
  if (groupedKey && (!accountActivity || Array.isArray(groupedValue))) {
    // Only compare counts that the producer defines in the same units.
    // An absent or malformed breakdown is unknown, not evidence of zero.
    if (!Array.isArray(groupedValue) || rows.length !== groupedValue.length || (!accountActivity && (typeof raw.total !== "number" || !Number.isInteger(raw.total) || raw.total < 0)) || categories.some(row => row.count < 0) || categories.length === 0) {
      return { ...base, state: "unavailable", count: null, message: "Scan details unavailable", nextStep: "Scan again to verify the result." };
    }
    if ((!accountActivity && raw.total !== input.count) || categories.reduce((sum, row) => sum + row.count, 0) !== input.count) {
      return { ...base, state: "inconsistent", count: null, message: "Counts do not agree", nextStep: "Scan again before clearing." };
    }
  }
  if (input.count > 0 && !Object.values(raw).some(Array.isArray) && raw.previewLimit !== 0 && raw.sampleCount !== 0) return { ...base, state: "unavailable", count: null, message: "Scan details unavailable", nextStep: "Scan again to verify the result." };
  if (input.count > 0 && datasets.length && datasets.every(dataset => dataset.rows === 0) && raw.truncated !== true && raw.previewLimit !== 0 && raw.sampleCount !== 0) return { ...base, state: "unavailable", count: null, message: "Scan details unavailable", nextStep: "Scan again to verify the result." };
  if (input.count === 0 && !Object.values(raw).some(Array.isArray) && raw.fileExists !== false && raw.hveFileExists !== false) return { ...base, state: "unavailable", count: null, message: "Scan details unavailable", nextStep: "Scan again to verify the result." };
  if (input.count === 0 && hasLimitedCleanupCoverage(input.id, raw)) {
    if (input.id === "remoteAccessLogs" || input.id === "gameLauncherLogs") return { ...base, state: "empty", message: "No logs found in selected locations", nextStep: "Other products and custom locations were not checked." };
    if (["credentialManager", "gitActivity", "wslData"].includes(input.id)) return { ...base, state: "empty", message: "No records found in checked sources", nextStep: "Review Scan scope for the sources included." };
    if (input.id === "recycleBin") return { ...base, state: "empty", message: "No deleted items found", nextStep: "Other accounts' Recycle Bins were not checked." };
    return { ...base, state: "limited", message: "No items found in checked locations", nextStep: "" };
  }
  if (input.count === 0) return { ...base, state: "empty", message: "No items found", nextStep: "No action is needed from this scan." };
  return { ...base, state: "found", message: `${input.count} ${cleanupCountUnit(input.id, input.count)} found`, nextStep: "Review details before clearing." };
}
