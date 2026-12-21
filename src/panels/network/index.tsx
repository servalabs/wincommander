import { Icon, Dialog, FormGroup, InputGroup, Button, Classes, type IconName } from "@/components/ui/bp";
import { useEffect, useState, useCallback, useRef } from "react";
import { useDebounceApply } from "../../hooks/useDebounceApply";
import useBackend, { BlocklistStatus } from "../../hooks/useBackend";
import AdapterControls from "./AdapterControls";
import { useAppState } from "../../context/AppContext";
import { reportSettingsWriteFailure } from "../../lib/settingsWriteRecovery";
import { isPrivilegedWriteBlocked, MACHINE_SCOPE_ELEVATION_MESSAGE } from "../../lib/machineScopeElevation";
import { useRolloutAccess } from "../../lib/rolloutStore";
import { ENFORCED_BLOCKLISTS_POLICY, enforcedBlocklistIds } from "../../lib/rolloutPolicy";
import { DNS_LOCKED_BY_POLICY_MESSAGE } from "../../lib/rolloutPolicy";
import useVisibility from "../../hooks/useVisibility";
import useEntitlements from "../../hooks/useEntitlements";
import SectionCard from "../../components/shared/SectionCard";
import UniversalCallout from "../../components/shared/UniversalCallout";
import UniversalToggle from "../../components/shared/UniversalToggle";
import ActivePorts from "../../components/network/ActivePorts";
import { Switch } from "../../components/ui/switch";
import PortGuardSection from "./PortGuardSection";
import IpFirewallCard from "./IpFirewallCard";
import WifiGuardSection from "./WifiGuardSection";
import { NetworkMaintenanceTools } from "./NetworkMaintenanceTools";
import { TelemetryProtectionDetails } from "./TelemetryProtectionDetails";
import { requireHostsChangeReceipt } from "../../lib/hostsProtection";
import { showSuccess, showError, showWarning } from "../../utils/toast";
import { BLOCKLISTS, blocklistBackendId } from "../../registry/features";
import { DNS_CATEGORIES, DNS_CATEGORY_DEFAULT_IDS, buildControldSlug, parseControldSlug } from "../../registry/dnsCategories";
import { blocklistLogos, companyLogos, software } from "@/assets/network";
import PanelHeader from "../../components/shared/PanelHeader";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../../components/ui/tabs";
import { useNetworkSessionState } from "./networkSessionState";
import { isPanelSurfaceVisible } from "../../lib/panelSurfaces";
import './index.css';

// Free tier is capped at this many ControlD Simple-Firewall categories.
const FREE_CONTROLD_LIMIT = 3;

// ─── Auto-apply debounce (5 s) ───────────────────────────────────────────────

// Blocklist logos resolve through the shared-asset manifest (assets/…).
// The inversion/height lookups below key on the SAME resolved URLs the <img>
// renders, so the equality checks still match after Vite fingerprints them.
const DNS_CATEGORY_LOGOS: Record<string, string[]> = {
    'ads':      [blocklistLogos['ads-logo-1.png'], blocklistLogos['tracker-logo.webp']],
    'porn':     [blocklistLogos['onlyfans-logo.webp'], blocklistLogos['pornhub-logo.png']],
    'dating':   [blocklistLogos['tinder-app-logo.png'], blocklistLogos['bumble-app-logo.png']],
    // drugs-logo.webp is a busy illustration that turns illegible at card
    // size — use the fallback category Icon instead (see dnsCategories.ts).
    'drugs':    [],
    'gambling': [blocklistLogos['bet365-logo.png'], blocklistLogos['parimatch-logo.png'], blocklistLogos['stake-logo.png'], blocklistLogos['1xbet-logo.png']],
    'gov':      [],
    'malware':  [],
    'phishing': [blocklistLogos['phishing-logo-1.webp']],
    // Use the newly supplied compressed Instagram mark. The former
    // instagram-logo.webp asset is retained in the bundle for compatibility,
    // but this is the logo rendered on the Social blocklist card.
    'social':   [blocklistLogos['telegram-logo.webp'], blocklistLogos['instagram.png'], blocklistLogos['snapchat-logo.webp']],
};

const DNS_LOGOS_NEEDING_INVERSION: string[] = [blocklistLogos['stake-logo.png']];

// These source images have intentionally different aspect ratios. The generic
// 30px / 60px thumbnail cap made the illustration marks too small and squeezed
// the Parimatch wordmark into an unreadable sliver in Network Control.
const DNS_LOGO_THUMBNAIL_CLASSES: Record<string, string> = {
    [blocklistLogos['ads-logo-1.png']]: " dns-bbc-logo-illustration",
    [blocklistLogos['tracker-logo.webp']]: " dns-bbc-logo-illustration",
    [blocklistLogos['phishing-logo-1.webp']]: " dns-bbc-logo-illustration",
    [blocklistLogos['parimatch-logo.png']]: " dns-bbc-logo-wordmark",
    [blocklistLogos['telegram-logo.webp']]: " dns-bbc-logo-telegram",
    [blocklistLogos['tinder-app-logo.png']]: " dns-bbc-logo-dating",
    [blocklistLogos['bumble-app-logo.png']]: " dns-bbc-logo-dating",
};

const BRAND_LOGOS: Record<string, string[]> = {
    'adobe': [companyLogos['adobe-logo.png'], software['photoshop.png'], software['illustrator.png'], software['premiere-pro.png']],
    'autodesk': [software['autodesk.png'], software['autocad.png'], software['3ds-max.png']],
    'altium': [software['altium-designer.svg']],
    'solidworks': [software['solidworks.svg']],
    'corel': [software['coreldraw.png']],
    'glasswire': [software['glasswire.png']],
    'lightburn': [software['lightburn.png']],
    'easeus': [software['easeus.png']],
    'wondershare': [software['wondershare.svg']],
    'piracy-torrent': [software['piratebay.png']],
    'ai-sites': [companyLogos['openai-logo.svg'], companyLogos['meta-logo.png'], companyLogos['google-logo.svg']],
    'telemetry-blocklist': [companyLogos['microsoft-logo.svg'], companyLogos['nvidia-logo.svg'], companyLogos['google-logo.svg']],
    'cloud-upload': [companyLogos['google-logo.svg'], companyLogos['microsoft-logo.svg']],
    'remote-access': [software['anydesk.png']],
};

const LOGOS_NEEDING_INVERSION = [
    companyLogos['openai-logo.svg'],
    software['autodesk.png'],
    software['piratebay.png'],
];

interface BlocklistItemProps {
    name: string;
    description: string;
    entryCount: number;
    isApplied: boolean;
    onToggle: (enabled: boolean) => void;
    loading?: boolean;
    disabled?: boolean;
    logos?: string[];
    /** Who enforces this list; the list shows on and cannot be switched here. */
    lockedBy?: string;
}

function BlocklistItem({ name, description, entryCount, isApplied, onToggle, loading, disabled, logos, lockedBy }: BlocklistItemProps) {
    if (lockedBy) {
        isApplied = true;
        disabled = true;
        description = `${description} Enforced by ${lockedBy}.`;
    }
    if (logos && logos.length > 0) {
        return (
            <button
                type="button"
                className={`blocklist-brand-card ${isApplied ? 'bbc-applied' : ''} ${loading ? 'bbc-loading' : ''}`}
                style={{ opacity: loading ? 0.7 : 1 }}
                disabled={disabled || loading}
                aria-pressed={isApplied}
                aria-label={`${isApplied ? 'Disable' : 'Enable'} ${name.replace(/-/g, ' ')} blocklist`}
                onClick={() => onToggle(!isApplied)}
            >
                <div className="bbc-top">
                    <div className="bbc-logos">
                        {logos.map((src, i) => (
                            <img
                                key={i}
                                src={src}
                                alt=""
                                className={`bbc-logo ${LOGOS_NEEDING_INVERSION.includes(src) ? 'invert-in-dark' : ''}`}
                            />
                        ))}
                    </div>
                    <span className="bbc-count">{entryCount.toLocaleString()} domains</span>
                </div>

                <div className="bbc-content">
                    <div className="bbc-text">
                        <div className="bbc-title">{name === 'telemetry-blocklist' ? 'telemetry' : name.replace(/-/g, ' ')}</div>
                        <div className="bbc-desc">{description}</div>
                    </div>
                    <div className="bbc-action">
                        {loading && <div className="loader-spinner small" style={{ marginRight: 8 }} />}
                        <div className={`wc-custom-switch ${isApplied ? 'is-on' : 'is-off'}`}>
                            <div className="wc-switch-knob">
                                {isApplied && <Icon icon="tick" size={10} color="var(--color-success)" />}
                            </div>
                        </div>
                    </div>
                </div>
            </button>
        );
    }

    return (
        <UniversalToggle
            label={`${name} (${entryCount.toLocaleString()} ENTRIES)`}
            description={description}
            checked={isApplied}
            onChange={onToggle}
            loading={loading}
            disabled={disabled}
            severity={isApplied ? "success" : "none"}
            icon="globe-network"
        />
    );
}

function DnsCategoryCard({
    id, label, description, icon, active, isAtLimit, disabled = false, onToggle,
}: {
    id: string; label: string; description: string; icon: IconName;
    active: boolean; isAtLimit: boolean; disabled?: boolean; onToggle: () => void;
}) {
    const logos = DNS_CATEGORY_LOGOS[id];
    return (
        <button
            type="button"
            className={`blocklist-brand-card${active ? ' bbc-applied' : ''}`}
            style={{ cursor: isAtLimit ? 'not-allowed' : 'pointer', opacity: isAtLimit ? 0.45 : 1 }}
            aria-pressed={active}
            aria-label={`${active ? 'Disable' : 'Enable'} ${label} DNS category`}
            disabled={isAtLimit || disabled}
            onClick={onToggle}
        >
            <div className="bbc-top">
                <div className="bbc-logos dns-bbc-logos">
                    {id === 'gov' ? (
                        <span style={{ fontFamily: 'var(--font-mono)', fontSize: 15, fontWeight: 900, letterSpacing: 3, color: 'var(--color-accent)', lineHeight: 1 }}>GOV.</span>
                    ) : logos && logos.length > 0 ? logos.map((src, i) => (
                        <img
                            key={i}
                            src={src}
                            alt=""
                            className={`bbc-logo dns-bbc-logo${id === 'social' ? ' dns-bbc-logo-social' : ''}${DNS_LOGO_THUMBNAIL_CLASSES[src] ?? ''}${DNS_LOGOS_NEEDING_INVERSION.includes(src) ? ' invert-in-dark' : ''}`}
                        />
                    )) : (
                        <span style={{ display: 'flex', alignItems: 'center', justifyContent: 'center', width: 36, height: 36, borderRadius: 8, background: 'var(--color-bg-tertiary)' }}>
                            <Icon icon={icon} size={20} />
                        </span>
                    )}
                </div>
                {isAtLimit && (
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 3, fontFamily: 'var(--font-mono)', fontSize: 8, fontWeight: 700, color: 'var(--color-text-muted)' }}>
                        <Icon icon="lock" size={9} /> PRO
                    </span>
                )}
            </div>
            <div className="bbc-content">
                <div className="bbc-text">
                    <div className="bbc-title">{label}</div>
                    <div className="bbc-desc">{description}</div>
                </div>
                <div className="bbc-action">
                    <div className={`wc-custom-switch ${active ? 'is-on' : 'is-off'}`}>
                        <div className="wc-switch-knob">
                            {active && <Icon icon="tick" size={10} color="var(--color-success)" />}
                        </div>
                    </div>
                </div>
            </div>
        </button>
    );
}

function resolveDnsProvider(provider: string | null): string {
    if (!provider) return "custom";
    const map: Record<string, string> = {
        Cloudflare_Malware_Adult: "cloudflare-malware-adult",
        AdGuard_Ads_Trackers: "adguard",
        Swiss_Firewall: "swiss-firewall",
        ControlD: "controld",
    };
    return map[provider] || "custom";
}


// ─── Auto-apply status pill ──────────────────────────────────────────────────

function AutoApplyPill({ status, secsLeft }: { status: string; secsLeft: number }) {
    if (status === 'idle') return null;
    return (
        <span className={`auto-apply-pill auto-apply-pill--${status}`}>
            {status === 'pending' && `Applying in ${secsLeft}s…`}
            {status === 'applying' && 'Applying…'}
            {status === 'applied' && 'Applied'}
            {status === 'failed' && 'Not confirmed — refresh DNS status'}
            {status === 'unknown' && 'Check DNS status'}
        </span>
    );
}

// ─── DNS card ────────────────────────────────────────────────────────────────

function NetworkAdaptersCard({ embedded = false }: { embedded?: boolean } = {}) {
    const { networkDnsStatus, refreshNetwork, patchAppSettings, appSettings, systemInfo } = useAppState();
    // ForceSecureDNS (Group Policy or Fleet) makes every DNS setting read-only; the backend refuses the
    // commands too, so this only stops the controls from offering what would fail.
    const dnsLockedByPolicy = typeof useRolloutAccess().policy.values.ForceSecureDNS?.value === "string";
    const elevationBlocked = isPrivilegedWriteBlocked(true, systemInfo?.isAdmin);
    const dnsWriteBlocked = elevationBlocked || dnsLockedByPolicy;
    const dnsBlockMessage = dnsLockedByPolicy ? DNS_LOCKED_BY_POLICY_MESSAGE : MACHINE_SCOPE_ELEVATION_MESSAGE;
    const { canUse: canUseTier } = useEntitlements();
    const isPaid = canUseTier('paid');
    const {
        getDNSStatus,
        setSecureDNS: applySecureDNS,
        clearSecureDNS,
        disableDnsCensorshipProtection,
    } = useBackend();

    // DNS state
    const ignoreDnsStatusUpdate = useRef(false);
    const [secureDNS, setSecureDNS] = useState<boolean | null>(null);
    const [dnsProvider, setDnsProvider] = useState("adguard");
    const [previousProvider, setPreviousProvider] = useState("adguard");
    const [dnsBusy, setDnsBusy] = useState(false);
    const [swissDialogOpen, setSwissDialogOpen] = useState(false);
    const [swissId, setSwissId] = useState("");
    const [swissDevice, setSwissDevice] = useState("");
    const [swissPrimary, setSwissPrimary] = useState("");
    const [swissSecondary, setSwissSecondary] = useState("");
    const [controldFilters, setControldFilters] = useState<Set<string>>(new Set());
    const [dnsLoading, setDnsLoading] = useState(!networkDnsStatus);
    const [dohGuide, setDohGuide] = useState<{ provider: string } | null>(null);
    // Advanced DNS (AdGuard / Enterprise Firewall / custom) disclosure — closed
    // by default so ControlD's Simple Firewall categories are the primary flow.
    const [advancedOpen, setAdvancedOpen] = useState(false);

    const persistedControldSlug = appSettings?.ideal?.network?.dns?.controlDFilterSlug ?? null;
    useEffect(() => {
        setControldFilters(parseControldSlug(persistedControldSlug));
    }, [persistedControldSlug]);

    // Censorship protection now lives on the Settings panel (IdentityPanel),
    // which reads/writes the same ideal.network.dns.censorshipProtection
    // setting. Still read here (read-only) so turning DNS off can lift it —
    // see handleDnsToggle below, which must disable it server-side when the
    // last thing carrying it (encrypted DNS) goes away.
    const censorshipProtectionRef = useRef(false);
    useEffect(() => {
        censorshipProtectionRef.current = Boolean(appSettings?.ideal?.network?.dns?.censorshipProtection);
    }, [appSettings?.ideal?.network?.dns?.censorshipProtection]);

    useEffect(() => {
        if (ignoreDnsStatusUpdate.current) {
            ignoreDnsStatusUpdate.current = false;
            return;
        }
        if (networkDnsStatus) {
            const provider = resolveDnsProvider(networkDnsStatus.provider || null);
            setSecureDNS(provider !== "custom");
            setDnsProvider(provider === "custom" ? "custom" : provider);
            setPreviousProvider(provider === "custom" ? "adguard" : provider);
            if (networkDnsStatus.dohId) setSwissId(networkDnsStatus.dohId);
            if (networkDnsStatus.deviceName) setSwissDevice(networkDnsStatus.deviceName);
            if (networkDnsStatus.provider === "Swiss_Firewall" && networkDnsStatus.servers?.length) {
                setSwissPrimary(networkDnsStatus.servers[0] || "");
                setSwissSecondary(networkDnsStatus.servers[1] || "");
            }
            setDnsLoading(false);
        }
    }, [networkDnsStatus]);

    const loadDns = useCallback(async (silent = false) => {
        if (!silent) setDnsLoading(true);
        try {
            const dnsRes = await getDNSStatus();
            if (dnsRes.success && dnsRes.data) {
                const provider = resolveDnsProvider(dnsRes.data.provider || null);
                setSecureDNS(provider !== "custom");
                setDnsProvider(provider === "custom" ? "custom" : provider);
                setPreviousProvider(provider === "custom" ? "adguard" : provider);
                if (dnsRes.data.dohId) setSwissId(dnsRes.data.dohId);
                if (dnsRes.data.deviceName) setSwissDevice(dnsRes.data.deviceName);
                if (dnsRes.data.provider === "Swiss_Firewall" && dnsRes.data.servers?.length) {
                    setSwissPrimary(dnsRes.data.servers[0] || "");
                    setSwissSecondary(dnsRes.data.servers[1] || "");
                }
            }
        } finally {
            if (!silent) setDnsLoading(false);
        }
    }, [getDNSStatus]);

    // eslint-disable-next-line react-hooks/exhaustive-deps
    useEffect(() => { if (!networkDnsStatus) void loadDns(); }, []);

    // Debounce auto-apply: the main DNS toggle and the Simple Firewall
    // categories each get a 5s debounce. Destructure schedule separately so
    // useCallback deps reference the stable fn.
    const dnsDebounce = useDebounceApply(5000);
    const { schedule: scheduleDns, cancel: cancelDns } = dnsDebounce;
    // Simple Firewall categories auto-apply 5s after the last toggle — same
    // debounce contract as DNS so the inline cards need no Apply button.
    const controldDebounce = useDebounceApply(5000);
    const { schedule: scheduleControld, cancel: cancelControld } = controldDebounce;

    // Optimistic-toggle state for the card row (updates immediately so the card
    // reads as on/off while the debounce countdown runs).
    const [optimisticDns, setOptimisticDns] = useState<boolean | null>(null);

    const effectiveDns = optimisticDns !== null ? optimisticDns : Boolean(secureDNS);

    // KT: refs let debounce callbacks read the latest values without re-creating
    // the debounced handler on every state change (which would reset the countdown).
    const dnsProviderRef = useRef(dnsProvider);
    useEffect(() => { dnsProviderRef.current = dnsProvider; }, [dnsProvider]);
    const controldFiltersRef = useRef(controldFilters);
    useEffect(() => { controldFiltersRef.current = controldFilters; }, [controldFilters]);

    // Apply a Simple Firewall (ControlD) filter set: activates the provider and
    // pushes the encrypted filter slug. Called by the debounced inline toggles
    // AND by the main toggle's auto-select-defaults path below.
    const applyControldSet = useCallback(async (nextSet: Set<string>) => {
        if (dnsWriteBlocked) { showError(dnsBlockMessage); return false; }
        // Free tier is capped at FREE_CONTROLD_LIMIT categories. The per-category
        // toggle enforces this, but the main-toggle auto-default path applies the
        // full 7-category default set; clamp here (preserving DNS_CATEGORIES
        // order) so no path can push a Free user past the cap, then sync the
        // visible grid to what was actually applied.
        const effectiveSet = (!isPaid && nextSet.size > FREE_CONTROLD_LIMIT)
            ? new Set(DNS_CATEGORIES.filter(c => nextSet.has(c.id)).slice(0, FREE_CONTROLD_LIMIT).map(c => c.id))
            : nextSet;
        const slug = buildControldSlug(effectiveSet);
        setDnsProvider("controld");
        setDnsBusy(true);
        try {
            const response = await applySecureDNS("controld", {
                filterSlug: slug || undefined,
                silent: true,
            });
            if (response.success) {
                ignoreDnsStatusUpdate.current = true;
                setSecureDNS(true);
                setControldFilters(effectiveSet);
                refreshNetwork(true, true);
                patchAppSettings({
                    ideal: { network: { dns: { provider: 'controld', controlDFilterSlug: slug || null } } },
                }).catch(reportSettingsWriteFailure);
            }
            return response.success;
        } finally { setDnsBusy(false); }
    }, [applySecureDNS, refreshNetwork, patchAppSettings, isPaid, dnsWriteBlocked, dnsBlockMessage]);

    const handleDnsToggle = useCallback(async (checked: boolean) => {
        if (dnsWriteBlocked) { showError(dnsBlockMessage); return; }
        if (secureDNS === null || dnsBusy) return;
        // Cancel any pending category-set apply first: the main toggle is a
        // more recent, more sweeping user action and must win. Without this,
        // an older pending category timer can fire after this one and either
        // revive DNS the user just turned off, or clobber the state this
        // toggle is about to set.
        cancelControld();
        // Optimistic update so the card reflects the new state immediately.
        setOptimisticDns(checked);
        // Optimistically reflect the default categories as active right away
        // (matches toggleControldCategory's immediate setControldFilters) so
        // the grid doesn't sit inactive for the full 5s debounce window while
        // the header already reads ON. Local UI state only — the actual
        // backend apply still runs inside the debounced callback below.
        let optimisticNextSet: Set<string> | null = null;
        if (checked && (dnsProviderRef.current === 'controld' || dnsProviderRef.current === 'custom' || !dnsProviderRef.current)) {
            optimisticNextSet = controldFiltersRef.current.size > 0
                ? controldFiltersRef.current
                : new Set(DNS_CATEGORY_DEFAULT_IDS);
            setControldFilters(optimisticNextSet);
        }
        scheduleDns(async () => {
            setOptimisticDns(null);
            try {
                if (!checked) {
                    setDnsBusy(true);
                    // Turning encrypted DNS off must also lift censorship protection:
                    // otherwise the port-53 block would remain with no encrypted resolver
                    // to carry DNS, breaking all name resolution.
                    let censorshipDisabled = true;
                    if (censorshipProtectionRef.current) {
                        const censorshipResponse = await disableDnsCensorshipProtection();
                        censorshipDisabled = censorshipResponse.success;
                        if (!censorshipDisabled) {
                            showError(censorshipResponse.error || "Failed to disable censorship protection");
                        }
                    }
                    const response = await clearSecureDNS();
                    if (response.success) {
                        ignoreDnsStatusUpdate.current = true;
                        setSecureDNS(false);
                        setDnsProvider("custom");
                        setControldFilters(new Set());
                        refreshNetwork(true, true);
                        patchAppSettings({ ideal: { network: { dns: { provider: null, censorshipProtection: censorshipDisabled ? false : censorshipProtectionRef.current, controlDFilterSlug: null } } } }).catch(reportSettingsWriteFailure);
                    }
                    return response.success && censorshipDisabled;
                } else if (dnsProviderRef.current === 'controld' || dnsProviderRef.current === 'custom' || !dnsProviderRef.current) {
                    // ControlD is the primary flow: turning the main toggle on with no
                    // categories picked yet auto-enables the sensible default set
                    // (everything except gov + social — those are opt-in, not defaults).
                    // nextSet was already computed and optimistically applied to
                    // local state above, before the debounce window started.
                    const nextSet = optimisticNextSet ?? (controldFiltersRef.current.size > 0
                        ? controldFiltersRef.current
                        : new Set(DNS_CATEGORY_DEFAULT_IDS));
                    setControldFilters(nextSet);
                    return await applyControldSet(nextSet);
                } else {
                    // An Advanced provider (AdGuard / Enterprise Firewall / custom) was
                    // previously active — re-enable that same provider.
                    setDnsBusy(true);
                    const provider = dnsProviderRef.current;
                    const response = await applySecureDNS(provider);
                    if (response.success) {
                        ignoreDnsStatusUpdate.current = true;
                        setSecureDNS(true);
                        setDnsProvider(provider);
                        refreshNetwork(true, true);
                        patchAppSettings({ ideal: { network: { dns: { provider } } } }).catch(reportSettingsWriteFailure);
                    } else {
                        setOptimisticDns(false);
                        setSecureDNS(false);
                    }
                    return response.success;
                }
            } finally { setDnsBusy(false); }
        });
    }, [secureDNS, dnsBusy, disableDnsCensorshipProtection, clearSecureDNS, applySecureDNS,
        applyControldSet, refreshNetwork, patchAppSettings, scheduleDns, cancelControld, dnsWriteBlocked, dnsBlockMessage]);

    const openDnsProGate = useCallback(() => {
        window.dispatchEvent(new CustomEvent("license-gate-open", {
            detail: { tab: "buy", featureLabel: "DNS Firewall Pro filtering" },
        }));
    }, []);

    // Turning off the last selected category auto-turns the main Encrypted
    // DNS toggle off too — keeps the UI/backend state coherent (never "DNS is
    // ON" with nothing actually applied).
    const clearDnsForEmptyCategories = useCallback(async () => {
        setDnsBusy(true);
        try {
            let censorshipDisabled = true;
            if (censorshipProtectionRef.current) {
                const censorshipResponse = await disableDnsCensorshipProtection();
                censorshipDisabled = censorshipResponse.success;
                if (!censorshipDisabled) {
                    showError(censorshipResponse.error || "Failed to disable censorship protection");
                }
            }
            const response = await clearSecureDNS();
            if (response.success) {
                ignoreDnsStatusUpdate.current = true;
                setSecureDNS(false);
                setDnsProvider("custom");
                refreshNetwork(true, true);
                patchAppSettings({ ideal: { network: { dns: { provider: null, censorshipProtection: censorshipDisabled ? false : censorshipProtectionRef.current, controlDFilterSlug: null } } } }).catch(reportSettingsWriteFailure);
            }
            return response.success && censorshipDisabled;
        } finally { setDnsBusy(false); }
    }, [clearSecureDNS, disableDnsCensorshipProtection, refreshNetwork, patchAppSettings]);

    const toggleControldCategory = (catId: string) => {
        if (dnsWriteBlocked) { showError(dnsBlockMessage); return; }
        if (dnsBusy) return;
        const willAdd = !controldFilters.has(catId);
        if (willAdd && !isPaid && controldFilters.size >= FREE_CONTROLD_LIMIT) {
            openDnsProGate();
            return;
        }
        const next = new Set(controldFilters);
        if (next.has(catId)) next.delete(catId);
        else next.add(catId);
        setControldFilters(next);
        // Cancel any pending main-toggle apply first: a category edit is a
        // more recent user action and must win. Without this, an older
        // pending DNS-off/on timer can fire after this one and clobber the
        // category state this edit is about to apply.
        cancelDns();
        // Auto-apply 5s after the last toggle (no modal, no Apply button).
        // Turning off the last category clears DNS entirely instead of
        // applying an empty ControlD filter set.
        scheduleControld(() => next.size === 0 ? clearDnsForEmptyCategories() : applyControldSet(next));
    };

    const applySwissFirewall = async () => {
        if (dnsWriteBlocked) { showError(dnsBlockMessage); return; }
        setDnsProvider("swiss-firewall");
        setSwissDialogOpen(false);
        setDnsBusy(true);
        const response = await applySecureDNS("swiss-firewall", {
            dohId: swissId,
            deviceName: swissDevice,
            primary: swissPrimary,
            secondary: swissSecondary,
            silent: true,
        });
        setDnsBusy(false);
        if (response.success) {
            setSecureDNS(true);
            setDohGuide({ provider: 'swiss-firewall' });
            refreshNetwork(true, true);
            patchAppSettings({ ideal: { network: { dns: { provider: 'swiss-firewall' } } } }).catch(reportSettingsWriteFailure);
        } else {
            setDnsProvider(previousProvider);
        }
    };

    const handleDnsRefresh = useCallback(async () => {
        setDnsLoading(true);
        try {
            await Promise.all([
                loadDns(true),
                refreshNetwork(true, true),
            ]);
        } finally {
            setDnsLoading(false);
        }
    }, [loadDns, refreshNetwork]);

    // Selecting AdGuard queues through the same 5s auto-apply lane as the main
    // DNS switch. Enterprise Firewall still uses its explicit dialog Apply.
    const handleSelectAdvancedProvider = useCallback((provider: string) => {
        if (dnsWriteBlocked) { showError(dnsBlockMessage); return; }
        if (dnsBusy) return;
        // Cancel any pending category-set apply first: this newer provider
        // selection must win after the shared DNS debounce fires.
        cancelDns();
        cancelControld();

        if (effectiveDns && dnsProvider === provider) {
            setOptimisticDns(false);
            scheduleDns(async () => {
                setOptimisticDns(null);
                try {
                    setDnsBusy(true);
                    let censorshipDisabled = true;
                    if (censorshipProtectionRef.current) {
                        const censorshipResponse = await disableDnsCensorshipProtection();
                        censorshipDisabled = censorshipResponse.success;
                        if (!censorshipDisabled) {
                            showError(censorshipResponse.error || "Failed to disable censorship protection");
                        }
                    }
                    const response = await clearSecureDNS();
                    if (response.success) {
                        ignoreDnsStatusUpdate.current = true;
                        setSecureDNS(false);
                        setDnsProvider("custom");
                        setControldFilters(new Set());
                        refreshNetwork(true, true);
                        patchAppSettings({
                            ideal: {
                                network: {
                                    dns: {
                                        provider: null,
                                        censorshipProtection: censorshipDisabled ? false : censorshipProtectionRef.current,
                                        controlDFilterSlug: null,
                                    },
                                },
                            },
                        }).catch(reportSettingsWriteFailure);
                    }
                    return response.success && censorshipDisabled;
                } finally { setDnsBusy(false); }
            });
            return;
        }

        setDnsProvider(provider);
        setOptimisticDns(true);
        setControldFilters(new Set());
        scheduleDns(async () => {
            setOptimisticDns(null);
            try {
                setDnsBusy(true);
                const response = await applySecureDNS(provider, { silent: true });
                if (response.success) {
                    ignoreDnsStatusUpdate.current = true;
                    setSecureDNS(true);
                    refreshNetwork(true, true);
                    patchAppSettings({
                        ideal: { network: { dns: { provider, controlDFilterSlug: null } } },
                    }).catch(reportSettingsWriteFailure);
                } else {
                    setDnsProvider(previousProvider);
                    setOptimisticDns(null);
                }
                return response.success;
            } finally { setDnsBusy(false); }
        });
    }, [dnsBusy, effectiveDns, dnsProvider, disableDnsCensorshipProtection, clearSecureDNS, applySecureDNS, previousProvider, refreshNetwork, patchAppSettings, scheduleDns, cancelDns, cancelControld, dnsWriteBlocked, dnsBlockMessage]);

    // An Advanced provider is "active" only once it's actually applied
    // (dnsProvider reflects backend state) — not merely selected in the UI.
    const isAdvancedProviderActive = effectiveDns && (dnsProvider === 'adguard' || dnsProvider === 'swiss-firewall' || dnsProvider === 'cloudflare-malware-adult');

    const recommendedDnsCategories = DNS_CATEGORIES.filter(category =>
        DNS_CATEGORY_DEFAULT_IDS.includes(category.id)
    );
    const optionalDnsCategories = DNS_CATEGORIES.filter(category =>
        !DNS_CATEGORY_DEFAULT_IDS.includes(category.id)
    );
    // Free keeps its existing three-category entitlement. The Recommended
    // switch therefore selects the full recommended set on paid editions and
    // the first three defaults on Free, matching applyControldSet's clamp.
    const recommendedSelectionIds = isPaid
        ? DNS_CATEGORY_DEFAULT_IDS
        : DNS_CATEGORY_DEFAULT_IDS.slice(0, FREE_CONTROLD_LIMIT);
    const allRecommendedActive = !isAdvancedProviderActive
        && recommendedSelectionIds.length > 0
        && recommendedSelectionIds.every(id => controldFilters.has(id));

    const toggleRecommendedCategories = (enabled: boolean) => {
        if (dnsBusy || isAdvancedProviderActive) return;

        const desired = new Set(controldFilters);
        DNS_CATEGORY_DEFAULT_IDS.forEach(id => desired.delete(id));
        if (enabled) {
            recommendedSelectionIds.forEach(id => desired.add(id));
        }

        // Keep the optimistic state identical to the set applyControldSet will
        // persist on Free, including when an optional category was already on.
        const next = (!isPaid && desired.size > FREE_CONTROLD_LIMIT)
            ? new Set(DNS_CATEGORIES.filter(category => desired.has(category.id))
                .slice(0, FREE_CONTROLD_LIMIT)
                .map(category => category.id))
            : desired;

        setControldFilters(next);
        cancelDns();
        scheduleControld(() => next.size === 0
            ? clearDnsForEmptyCategories()
            : applyControldSet(next)
        );
    };
    const advancedProviderLabel = dnsProvider === 'adguard' ? 'AdGuard' : dnsProvider === 'swiss-firewall' ? 'Enterprise Firewall' : 'Custom DNS';

    const headerRight = (
                    <div className="dns-header-right">
                        <AutoApplyPill status={dnsDebounce.status} secsLeft={dnsDebounce.secsLeft} />
                        <span className="dns-toggle-cluster">
                            {dnsWriteBlocked && <span className="text-[10px] text-[var(--warn)]">{dnsLockedByPolicy ? "Managed by your organisation" : "Requires an administrator"}</span>}
                            <span className="recommended-pill__label">Recommended</span>
                            <Switch
                                checked={effectiveDns}
                                onCheckedChange={(next) => handleDnsToggle(next)}
                                disabled={secureDNS === null || dnsBusy || dnsWriteBlocked}
                                size="sm"
                                aria-label="Encrypted DNS"
                            />
                        </span>
                        <button
                            type="button"
                            className="refresh-btn"
                            onClick={() => { void handleDnsRefresh(); }}
                            disabled={dnsLoading}
                            aria-label="Refresh encrypted DNS status"
                            title="Re-scan"
                        >
                            <Icon icon="refresh" size={14} className={dnsLoading ? "spinning" : ""} />
                        </button>
                    </div>
    );

    const body = (
        <>
                {/* Provider picker — the old full-width Encrypted-DNS toggle card
                    is gone; the state lives in the header pill above. The picker
                    is always rendered so users can change providers without first
                    toggling DoH on (picking a provider also enables it). */}
                <div className="dns-content" style={{ position: 'relative' }}>
                    {dnsLoading && (
                        <div className="scanning-overlay">
                            <div className="loader-spinner" />
                        </div>
                    )}
                    <div style={{ opacity: dnsLoading ? 0.3 : 1, pointerEvents: dnsLoading ? 'none' : 'auto' }}>
                        {isAdvancedProviderActive && (
                            <UniversalCallout
                                message={`${advancedProviderLabel} is active as your DNS provider — DNS Firewall categories below are inactive until you switch back.`}
                                intent="warning"
                                className="mb-3"
                            />
                        )}
                        {/* DNS Firewall categories — the primary DNS flow. Each
                            card toggles a category and auto-applies after a 5s
                            debounce (no Apply button). Government and Social
                            Media remain explicit opt-ins, separate from the
                            recommended protection set. */}
                        <div className="simple-firewall-inline">
                            <section className="dns-category-group" aria-labelledby="dns-recommended-heading">
                                <div className="dns-category-group__header dns-category-group__header--recommended">
                                    <div className="dns-category-group__heading">
                                        <h3 id="dns-recommended-heading" className="dns-provider-grid__label simple-firewall-title">
                                            Recommended
                                        </h3>
                                    </div>
                                    <div className="dns-category-group__actions">
                                    {!isPaid && (
                                        <span className={`font-mono text-[9px] ${controldFilters.size >= FREE_CONTROLD_LIMIT ? 'text-[var(--color-accent)]' : 'text-[var(--color-text-muted)]'}`}>
                                            {controldFilters.size >= FREE_CONTROLD_LIMIT
                                                ? `${controldFilters.size}/${FREE_CONTROLD_LIMIT} — Pro for more`
                                                : `${controldFilters.size}/${FREE_CONTROLD_LIMIT} free`}
                                        </span>
                                    )}
                                        <AutoApplyPill status={controldDebounce.status} secsLeft={controldDebounce.secsLeft} />
                                        <span className="dns-provider-grid__count">
                                            {controldFilters.size} of {DNS_CATEGORIES.length} active
                                        </span>
                                        <Switch
                                            checked={allRecommendedActive}
                                            onCheckedChange={toggleRecommendedCategories}
                                            size="sm"
                                            disabled={dnsBusy || isAdvancedProviderActive || dnsWriteBlocked}
                                            aria-label="Apply recommended DNS Firewall categories"
                                        />
                                    </div>
                                </div>
                                <div className={`simple-firewall-grid${isAdvancedProviderActive ? ' simple-firewall-grid--inactive' : ''}`}>
                                    {recommendedDnsCategories.map(cat => {
                                        const active = !isAdvancedProviderActive && controldFilters.has(cat.id);
                                        const isAtLimit = !isAdvancedProviderActive && !isPaid && !active && controldFilters.size >= FREE_CONTROLD_LIMIT;
                                        return (
                                            <DnsCategoryCard
                                                key={cat.id}
                                                id={cat.id}
                                                label={cat.label}
                                                description={cat.description}
                                                icon={cat.icon}
                                                active={active}
                                                isAtLimit={isAtLimit}
                                                disabled={dnsWriteBlocked}
                                                onToggle={() => toggleControldCategory(cat.id)}
                                            />
                                        );
                                    })}
                                </div>
                            </section>

                            <section className="dns-category-group dns-category-group--optional" aria-labelledby="dns-optional-heading">
                                <div className="dns-category-group__header">
                                    <div className="dns-category-group__heading">
                                        <h3 id="dns-optional-heading" className="dns-provider-grid__label simple-firewall-title">
                                            Optional
                                        </h3>
                                        <span className="dns-category-group__description">
                                            Government and social media are off by default because they can block everyday services.
                                        </span>
                                    </div>
                                </div>
                                <div className={`simple-firewall-grid simple-firewall-grid--optional${isAdvancedProviderActive ? ' simple-firewall-grid--inactive' : ''}`}>
                                    {optionalDnsCategories.map(cat => {
                                        const active = !isAdvancedProviderActive && controldFilters.has(cat.id);
                                        const isAtLimit = !isAdvancedProviderActive && !isPaid && !active && controldFilters.size >= FREE_CONTROLD_LIMIT;
                                        return (
                                            <DnsCategoryCard
                                                key={cat.id}
                                                id={cat.id}
                                                label={cat.label}
                                                description={cat.description}
                                                icon={cat.icon}
                                                active={active}
                                                isAtLimit={isAtLimit}
                                                disabled={dnsWriteBlocked}
                                                onToggle={() => toggleControldCategory(cat.id)}
                                            />
                                        );
                                    })}
                                </div>
                            </section>
                        </div>

                        {/* Advanced DNS — AdGuard / Enterprise Firewall / custom
                            provider selection. Collapsed by default: this is an
                            alternative to the ControlD category flow above, not
                            a primary control. */}
                        <div className="advanced-dns-disclosure">
                            <button
                                type="button"
                                className="advanced-dns-disclosure__trigger"
                                onClick={() => setAdvancedOpen(v => !v)}
                                aria-expanded={advancedOpen}
                            >
                                <Icon icon={advancedOpen ? 'chevron-down' : 'chevron-right'} size={12} />
                                <span>Advanced DNS</span>
                                {isAdvancedProviderActive && (
                                    <span className="advanced-dns-disclosure__badge">{advancedProviderLabel} active</span>
                                )}
                            </button>
                            {advancedOpen && (
                                <div className="advanced-dns-disclosure__body">
                                    <span className="dns-provider-grid__hint">
                                        Use a different provider instead of DNS Firewall categories.
                                    </span>
                                    <div className="advanced-dns-options">
                                        <button
                                            type="button"
                                            className={`advanced-dns-option${dnsProvider === 'adguard' ? ' advanced-dns-option--active' : ''}`}
                                            disabled={dnsBusy || dnsWriteBlocked}
                                            onClick={() => { void handleSelectAdvancedProvider('adguard'); }}
                                        >
                                            <Icon icon="shield" size={14} />
                                            <div className="advanced-dns-option__text">
                                                <span className="advanced-dns-option__title">AdGuard</span>
                                                <span className="advanced-dns-option__desc">Ads &amp; tracker blocking DNS</span>
                                            </div>
                                            {dnsProvider === 'adguard' && <Icon icon="tick" size={13} className="text-[var(--color-success)]" />}
                                        </button>
                                        <button
                                            type="button"
                                            className={`advanced-dns-option${dnsProvider === 'swiss-firewall' ? ' advanced-dns-option--active' : ''}`}
                                            disabled={dnsBusy || dnsWriteBlocked}
                                            onClick={() => { if (dnsWriteBlocked) { showError(dnsBlockMessage); return; } setSwissDialogOpen(true); }}
                                        >
                                            <Icon icon="endorsed" size={14} />
                                            <div className="advanced-dns-option__text">
                                                <span className="advanced-dns-option__title">Enterprise Firewall</span>
                                                <span className="advanced-dns-option__desc">Per-device filtering via your organisation's account</span>
                                            </div>
                                            {dnsProvider === 'swiss-firewall' && <Icon icon="tick" size={13} className="text-[var(--color-success)]" />}
                                        </button>
                                    </div>
                                </div>
                            )}
                        </div>
                    </div>
                </div>

                {dohGuide && (
                    <div className="doh-guide">
                        <div className="doh-guide__header">
                            <div className="flex items-center gap-2">
                                <Icon icon="tick-circle" size={13} className="text-[var(--color-success)]" />
                                <span className="font-mono text-[10px] font-bold tracking-wider text-[var(--color-text-primary)] uppercase">
                                    Internet filter applied
                                </span>
                            </div>
                            <button className="doh-guide__close" onClick={() => setDohGuide(null)} aria-label="Dismiss">
                                <Icon icon="cross" size={11} />
                            </button>
                        </div>
                    </div>
                )}

                {/* WebRTCLeakInline moved out of this card — now sits inside the
                    PortGuard "Port Watch & Firewall" body so the Network row 1
                    section reads as a single "outbound surface" group and the
                    DNS card no longer overflows when the picker grid is wide. */}

        </>
    );


    return (
        <>
            {embedded ? (
                <>
                    <section className="firewall-subcard firewall-subcard--dns">
                        <header className="firewall-subcard__header">
                            <div className="firewall-subcard__title">
                                <Icon icon="cloud" size={13} />
                                <span>DNS Firewall</span>
                            </div>
                            {headerRight}
                        </header>
                        {body}
                    </section>
                </>
            ) : (
                <SectionCard
                    title="DNS Firewall"
                    icon="cloud"
                    className="ncr-stretch-card dns-firewall-card"
                    headerRight={headerRight}
                >
                    {body}
                </SectionCard>
            )}

            {/* Enterprise Firewall config dialog */}
            <Dialog
                isOpen={swissDialogOpen}
                onClose={() => { setSwissDialogOpen(false); setDnsProvider(previousProvider); }}
                title="Enterprise Firewall"
                className={`wc-dialog swiss-dialog ${document.documentElement.classList.contains('light') ? '' : Classes.DARK}`}
                icon="endorsed"
                style={{ width: 520 }}
            >
                <div className="wc-dialog-body" style={{ padding: '24px 28px 20px' }}>
                    <p className="font-mono text-[10px] text-[var(--color-text-muted)] uppercase tracking-widest mb-5">
                        Per-device DNS filtering via your Enterprise Firewall account
                    </p>
                    <div className="flex flex-col gap-4">
                        <div className="grid grid-cols-2 gap-3">
                            <FormGroup label={<span className="font-mono text-[10px] tracking-wider text-[var(--color-text-secondary)]">CUSTOMER ID</span>} style={{ marginBottom: 0 }}>
                                <InputGroup
                                    leftIcon="id-number"
                                    placeholder="e.g. c39532"
                                    value={swissId}
                                    onChange={(e) => setSwissId(e.target.value.trim())}
                                    className="enterprise-input"
                                />
                            </FormGroup>
                            <FormGroup label={<span className="font-mono text-[10px] tracking-wider text-[var(--color-text-secondary)]">DEVICE NAME</span>} style={{ marginBottom: 0 }}>
                                <InputGroup
                                    leftIcon="desktop"
                                    placeholder="e.g. Work-Laptop"
                                    value={swissDevice}
                                    onChange={(e) => setSwissDevice(e.target.value)}
                                    className="enterprise-input"
                                />
                            </FormGroup>
                        </div>
                        <div className="grid grid-cols-2 gap-3">
                            <FormGroup label={<span className="font-mono text-[10px] tracking-wider text-[var(--color-text-secondary)]">PRIMARY DNS (IPv4)</span>} style={{ marginBottom: 0 }}>
                                <InputGroup
                                    leftIcon="ip-address"
                                    placeholder="45.90.28.0"
                                    value={swissPrimary}
                                    onChange={(e) => setSwissPrimary(e.target.value.trim())}
                                    className="enterprise-input"
                                />
                            </FormGroup>
                            <FormGroup label={<span className="font-mono text-[10px] tracking-wider text-[var(--color-text-secondary)]">SECONDARY DNS (IPv4)</span>} style={{ marginBottom: 0 }}>
                                <InputGroup
                                    leftIcon="ip-address"
                                    placeholder="45.90.30.0"
                                    value={swissSecondary}
                                    onChange={(e) => setSwissSecondary(e.target.value.trim())}
                                    className="enterprise-input"
                                />
                            </FormGroup>
                        </div>
                    </div>
                </div>
                <div className="wc-dialog-footer" style={{ padding: '16px 28px', borderTop: '1px solid var(--color-border)' }}>
                    <div className="flex justify-end items-center gap-3">
                        <Button
                            text="Cancel"
                            onClick={() => { setSwissDialogOpen(false); setDnsProvider(previousProvider); }}
                            minimal
                        />
                        <Button
                            intent="primary"
                            text={dnsBusy ? "Applying…" : "Apply Now"}
                            icon={dnsBusy ? undefined : "endorsed"}
                            loading={dnsBusy}
                            disabled={!swissId || !swissDevice || !swissPrimary || !swissSecondary || dnsBusy}
                            onClick={applySwissFirewall}
                        />
                    </div>
                </div>
            </Dialog>
        </>
    );
}

// ─── Hosts Protection (blocklists only) ──────────────────────────────────────

function NetworkSecurityControls() {
    const { networkBlocklistStatus, refreshNetwork, systemInfo } = useAppState();
    const needsElevation = isPrivilegedWriteBlocked(true, systemInfo?.isAdmin);
    const visibility = useVisibility();
    const rollout = useRolloutAccess();
    const enforcedIds = enforcedBlocklistIds(rollout.policy);
    const enforcedBy = rollout.policy.values[ENFORCED_BLOCKLISTS_POLICY]?.source === 'fleet' ? 'Fleet' : 'Group Policy';
    const lockedBy = (name: string) => (enforcedIds.includes(name) ? enforcedBy : undefined);
    const {
        getBlocklistStatus,
        addBlocklistToHosts,
        removeBlocklistFromHosts,
        undoHostsBlocklistChange,
        setHostsRecommendedProtection,
    } = useBackend();

    const [status, setStatus] = useState<BlocklistStatus | null>(networkBlocklistStatus);
    const [isScanning, setIsScanning] = useState(!networkBlocklistStatus);
    const [actionLoading, setActionLoading] = useState<string | null>(null);
    const [statusError, setStatusError] = useState<string | null>(null);

    const blocklistInfo: Record<string, { description: string }> = Object.fromEntries(
        BLOCKLISTS.map((b) => [blocklistBackendId(b), { description: b.description }])
    );

    useEffect(() => {
        if (networkBlocklistStatus) {
            setStatus(networkBlocklistStatus);
            setIsScanning(false);
        }
    }, [networkBlocklistStatus]);

    // eslint-disable-next-line react-hooks/exhaustive-deps
    useEffect(() => { if (!networkBlocklistStatus) void loadStatus(); }, []);

    const loadStatus = useCallback(async (silent = false) => {
        if (!silent) setIsScanning(true);
        try {
            const result = await getBlocklistStatus();
            if (result.success && result.data) {
                setStatusError(null);
                const data = result.data;
                if (!Array.isArray(data.applied)) data.applied = [];
                setStatus(data);
            } else {
                setStatus(null);
                setStatusError(result.error || 'Protection could not be verified. Refresh to try again.');
                showError(result.error || 'Failed to fetch blocklist status');
            }
        } catch {
            setStatus(null);
            setStatusError('Protection could not be verified. Refresh to try again.');
            showError('An unexpected error occurred while scanning');
        } finally {
            if (!silent) setIsScanning(false);
        }
    }, [getBlocklistStatus]);

    const handleToggle = async (name: string, enabled: boolean) => {
        if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
        setActionLoading(name);
        try {
            const result = enabled
                ? await addBlocklistToHosts(name)
                : await removeBlocklistFromHosts(name);
            const receipt = requireHostsChangeReceipt(result);
            showSuccess(`${name} blocklist ${enabled ? 'applied' : 'removed'} and verified. Undo is available in Hosts Protection.`);
            if (receipt.dnsWarning) showWarning(receipt.dnsWarning);
        } catch (cause) {
            showError(cause instanceof Error ? cause.message : 'The blocking change failed.');
        } finally {
            await loadStatus(true);
            void refreshNetwork(true, true);
            setActionLoading(null);
        }
    };

    const group2Names = ['piracy-torrent', 'cloud-upload', 'ai-sites', 'remote-access', 'social-media'];
    const group1 = status?.available?.filter(item => !group2Names.includes(item.name)) || [];
    const group2 = status?.available?.filter(item => group2Names.includes(item.name)) || [];

    const handleSelectAll = async (enabled: boolean) => {
        if (needsElevation) { showError(MACHINE_SCOPE_ELEVATION_MESSAGE); return; }
        setActionLoading('all');
        try {
            const receipt = requireHostsChangeReceipt(await setHostsRecommendedProtection(enabled));
            if (receipt.dnsWarning) showWarning(receipt.dnsWarning);
            showSuccess(enabled ? 'Standard blocklists enabled' : 'Standard blocklists disabled');
        } catch (cause) {
            showError(cause instanceof Error ? cause.message : 'Some blocklists could not be verified.');
        } finally {
            await loadStatus(true);
            void refreshNetwork(true, true);
            setActionLoading(null);
        }
    };

    const allApplied = group1.length > 0 && group1.every(a => status?.applied?.includes(a.name) && a.verification?.state === 'verified');
    const anyLoading = actionLoading !== null;

    const undoLastChange = async () => {
        if (needsElevation || anyLoading) return;
        setActionLoading('undo');
        try {
            const receipt = requireHostsChangeReceipt(await undoHostsBlocklistChange());
            showSuccess('Last WinCom blocking change undone and verified.');
            if (receipt.dnsWarning) showWarning(receipt.dnsWarning);
        } catch (cause) {
            showError(cause instanceof Error ? cause.message : 'Undo failed.');
        } finally {
            await loadStatus(true);
            void refreshNetwork(true, true);
            setActionLoading(null);
        }
    };

    if (!isPanelSurfaceVisible("networkProtection", visibility)) return null;

    return (
        // Two independent primary cards: DNS filtering and hosts-file
        // protection are related, but no longer hidden inside a third wrapper.
        <div className="network-security-cards">
            <div data-tour="network-dns-firewall"><NetworkAdaptersCard /></div>
            <div data-tour="network-hosts-protection"><SectionCard
                title="Hosts Protection"
                icon="shield"
                className="network-security-card hosts-protection-card"
                headerRight={(
                    <div className="network-security-card__header-actions">
                            {group1.length > 0 && (
                                <div className="recommended-pill">
                                    <span className="recommended-pill__label">Recommended</span>
                                    <Switch
                                        checked={allApplied}
                                        onCheckedChange={(next) => handleSelectAll(next)}
                                        size="sm"
                                        disabled={isScanning || anyLoading || needsElevation}
                                        aria-label="Apply recommended protection"
                                    />
                                </div>
                            )}
                            <button
                                type="button"
                                className="refresh-btn"
                                onClick={(e) => { e.stopPropagation(); loadStatus(); }}
                                disabled={isScanning || anyLoading}
                                aria-label="Refresh hosts protection status"
                                title="Refresh hosts protection status"
                            >
                                <Icon icon="refresh" size={14} className={isScanning ? 'spinning' : ''} />
                            </button>
                    </div>
                )}
            >
                {needsElevation && <p role="alert" className="text-xs text-[var(--warn)]">{MACHINE_SCOPE_ELEVATION_MESSAGE}</p>}
                {statusError && <p role="alert" className="text-xs text-[var(--warn)]">{statusError}</p>}
                {status?.undo?.available && <Button small minimal icon="undo" disabled={anyLoading || isScanning || needsElevation} onClick={() => void undoLastChange()}>Undo last blocking change</Button>}
                <div className="blocklists-container">
                        {isScanning ? (
                            <div className="scanning-overlay"><div className="loader-spinner" /></div>
                        ) : (
                            <div className="blocklist-groups-wrapper">
                                {group1.length > 0 && (
                                    <div className="blocklist-group">
                                        <div className="group-header">
                                            <div className="flex flex-col gap-1">
                                                <span className="group-title">STANDARD PROTECTION</span>
                                                <span className="group-desc">Telemetry, advertising, and analytics blocking</span>
                                            </div>
                                        </div>
                                        <div className="blocklists-grid four-columns">
                                            {group1.map(item => (
                                                <div key={item.name} className="flex min-w-0 flex-col gap-2">
                                                <BlocklistItem
                                                    name={item.name}
                                                    description={blocklistInfo[item.name]?.description || 'No description available'}
                                                    entryCount={item.entries}
                                                    isApplied={status?.applied?.includes(item.name) || false}
                                                    onToggle={(enabled) => handleToggle(item.name, enabled)}
                                                    loading={actionLoading === item.name}
                                                    disabled={anyLoading || needsElevation}
                                                    logos={BRAND_LOGOS[item.name]}
                                                    lockedBy={lockedBy(item.name)}
                                                />
                                                {item.name === 'telemetry-blocklist' && <TelemetryProtectionDetails status={status} disabled={anyLoading || needsElevation} onRepair={() => void handleToggle(item.name, true)} />}
                                                </div>
                                            ))}
                                        </div>
                                    </div>
                                )}

                                {group2.length > 0 && (
                                    <div className="blocklist-group">
                                        <div className="group-header">
                                            <span className="group-title">CONTENT FILTERING</span>
                                            <span className="group-desc">Optional blocks for AI, piracy, cloud uploads, and remote access</span>
                                        </div>
                                        <div className="blocklists-grid three-columns">
                                            {group2.map(item => (
                                                <BlocklistItem
                                                    key={item.name}
                                                    name={item.name === 'telemetry-blocklist' ? 'TELEMETRY' : item.name.replace(/-/g, ' ').toUpperCase()}
                                                    description={blocklistInfo[item.name]?.description || 'No description available'}
                                                    entryCount={item.entries}
                                                    isApplied={status?.applied?.includes(item.name) || false}
                                                    onToggle={(enabled) => handleToggle(item.name, enabled)}
                                                    loading={actionLoading === item.name}
                                                    disabled={anyLoading || needsElevation}
                                                    logos={BRAND_LOGOS[item.name]}
                                                    lockedBy={lockedBy(item.name)}
                                                />
                                            ))}
                                        </div>
                                    </div>
                                )}
                            </div>
                        )}
                </div>
            </SectionCard></div>
        </div>
    );
}

// ─── Tab: Ports & connections ─────────────────────────────────────────────────

function PortsAndConnectionsTab() {
    const visibility = useVisibility();
    const showActivePorts = visibility.isVisible({ minDensity: "expert", capability: ["network"] });

    return (
        <div className="network-panel-sections">
            <div className="network-control-row network-control-row--active">
                <div className="ncr-main">
                    <PortGuardSection />
                </div>
            </div>
            <div className="network-control-row network-control-row--active"><div className="ncr-main"><IpFirewallCard /></div></div>

            {showActivePorts && (
                <div className="network-control-row network-control-row--active">
                    <div className="ncr-main">
                        <ActivePorts />
                    </div>
                </div>
            )}
        </div>
    );
}

// ─── Tab: Adapters, Wi-Fi Guard & Diagnostics ──────────────────────────────────

function AdaptersWifiGuardDiagnosticsTab() {

    return (
        <div className="network-panel-sections">
            <div className="network-control-row network-control-row--active">
                <div className="ncr-main">
                    <NetworkMaintenanceTools
                        adapterControls={
                            <SectionCard
                                title={"Adapters & Wi-Fi Guard"}
                                icon="globe-network"
                                className="ncr-stretch-card"
                            >
                                <div className="merged-adapters-wifi-guard">
                                    <AdapterControls />
                                    {/* Segment 2 — Wi-Fi Guard (fake hotspot / rogue AP detector) */}
                                    <section className="merged-segment merged-segment--wifi">
                                        <div className="merged-segment__body">
                                            <WifiGuardSection embedded />
                                        </div>
                                    </section>
                                </div>
                            </SectionCard>
                        }
                    />
                </div>
            </div>
        </div>
    );
}

// ─── Panel ────────────────────────────────────────────────────────────────────

function NetworkPanel() {
    const visibility = useVisibility();
    const showNetwork = visibility.isVisible({ capability: ["network"] });
    // Default tab is 'dns' (DNS & blocklists) — a guide-tour step anchors
    // data-tour="network-security-controls" (inside NetworkSecurityControls,
    // rendered by this tab) with no openEvent, so it must be visible the
    // instant the panel mounts or the tour polls for an anchor that never
    // appears. See content/guide/topics.ts: network-tour-security-controls.
    const [activeTab, setActiveTab] = useNetworkSessionState("network.active-tab", "dns");
    useEffect(() => {
        const openDnsBlocklists = () => setActiveTab("dns");
        window.addEventListener("open-network-dns-blocklists", openDnsBlocklists);
        return () => window.removeEventListener("open-network-dns-blocklists", openDnsBlocklists);
    }, [setActiveTab]);

    return (
        <div className="h-full flex flex-col items-start">
            <div className="w-full max-w-7xl p-6 network-panel-stack">
                <PanelHeader
                    panelId="network"
                    title="Network Control"
                    description="See and control what your PC talks to — DNS, firewall rules, blocklists, and saved Wi-Fi networks."
                />

                <Tabs value={activeTab} onValueChange={setActiveTab}>
                    <TabsList className="w-full flex-wrap justify-start">
                        <TabsTrigger value="dns">DNS &amp; blocklists</TabsTrigger>
                        {showNetwork && <TabsTrigger value="ports">Ports &amp; connections</TabsTrigger>}
                        {showNetwork && <TabsTrigger value="adapters-diagnostics">Adapters, Wi-Fi Guard &amp; Diagnostics</TabsTrigger>}
                    </TabsList>
                    <TabsContent value="dns"><NetworkSecurityControls /></TabsContent>
                    {showNetwork && (
                        <TabsContent value="ports"><PortsAndConnectionsTab /></TabsContent>
                    )}
                    {showNetwork && (
                        <TabsContent value="adapters-diagnostics"><AdaptersWifiGuardDiagnosticsTab /></TabsContent>
                    )}
                </Tabs>

                <div className="h-12"></div>
            </div>
        </div>
    );
}

export default NetworkPanel;
