// Look-away sensitivity: a preset selector plus "Fine tune" sliders.
// The backend resolves the stored profile again at every start (shield_sensitivity.rs),
// so this control only edits `app.localPrivacyShieldSensitivity`.
import { Icon, Slider, Switch } from "@/components/ui/bp";
import { Segmented } from "@/components/ui/segmented";
import { useEffect, useRef, useState } from "react";
import { useAppState } from "../../context/AppContext";
import { reportSettingsWriteFailure } from "../../lib/settingsWriteRecovery";
import {
    SHIELD_SENSITIVITY_LIMITS as LIMITS,
    editShieldSensitivity,
    resolveShieldSensitivity,
    selectShieldSensitivityMode,
    shieldSensitivityToStored,
    type ResolvedShieldSensitivity,
} from "../../lib/privacyShieldSensitivity";
import type { ShieldSensitivityMode } from "../../types/settings";

const MODE_SUMMARY: Record<ShieldSensitivityMode, string> = {
    strict: "Blurs the moment you turn even slightly away. Best for shared or public spaces.",
    balanced: "Everyday use: glances at a keyboard, notes or a second monitor, a sneeze or leaning back do nothing. A tilted or partly visible face only blurs. The screen blacks out about a second after the side of your face shows, and a few seconds after your face leaves the frame.",
    relaxed: "Most forgiving: a bigger turn and longer grace before anything happens.",
    custom: "Your own values. Changing any slider below switches to Custom.",
};

function TuneSlider({ label, value, min, max, step, current, onChange, disabled }: {
    label: string; value: string; min: number; max: number; step: number; current: number;
    onChange: (v: number) => void; disabled: boolean;
}) {
    return (
        <div className="flex flex-col gap-1">
            <div className="flex justify-between text-[11px] text-[var(--shield-text-subtle)]">
                <span>{label}</span>
                <span className="font-mono tabular-nums text-[var(--color-accent)]">{value}</span>
            </div>
            <Slider ariaLabel={label} min={min} max={max} stepSize={step} labelRenderer={false} value={current} onChange={onChange} disabled={disabled} />
        </div>
    );
}

const seconds = (value: number) => (value === 0 ? "off" : `${value}s`);

export default function ShieldSensitivityControl({ running, fleetManaged }: { running: boolean; fleetManaged: boolean }) {
    const { appSettings, patchAppSettings } = useAppState();
    const [profile, setProfile] = useState<ResolvedShieldSensitivity | null>(null);
    const [showFineTune, setShowFineTune] = useState(false);
    const changed = useRef(false);

    // Hydrate once; later settings polls must not overwrite what the user just picked.
    useEffect(() => {
        if (!appSettings || profile) return;
        setProfile(resolveShieldSensitivity(appSettings.app?.localPrivacyShieldSensitivity, appSettings.app?.localPrivacyShieldLookAwayDelaySeconds));
    }, [appSettings, profile]);

    useEffect(() => {
        if (!profile || !changed.current || fleetManaged) return;
        const timer = setTimeout(() => {
            patchAppSettings({ app: { localPrivacyShieldSensitivity: shieldSensitivityToStored(profile) } }).catch(reportSettingsWriteFailure);
        }, 400);
        return () => clearTimeout(timer);
    }, [profile, fleetManaged, patchAppSettings]);

    if (!profile) return null;
    const locked = running || fleetManaged;
    const update = (next: ResolvedShieldSensitivity) => { changed.current = true; setProfile(next); };
    const edit = (change: Partial<Omit<ResolvedShieldSensitivity, "mode">>) => update(editShieldSensitivity(profile, change));
    const presenceOnlyApplies = profile.mode === "relaxed" || profile.mode === "custom";

    return (
        <div className="mt-4 pt-4 border-t border-[var(--shield-inner-border)] flex flex-col gap-3">
            <span className="text-[13px] text-[var(--shield-text-primary)]">Look-away sensitivity</span>
            <div className={locked ? "opacity-50 pointer-events-none" : ""}>
                <Segmented
                    value={profile.mode}
                    onValueChange={(mode) => { if (!locked) update(selectShieldSensitivityMode(profile, mode as ShieldSensitivityMode)); }}
                    options={[
                        { value: "strict", label: "Strict" },
                        { value: "balanced", label: "Balanced" },
                        { value: "relaxed", label: "Relaxed" },
                        { value: "custom", label: "Custom" },
                    ]}
                    size="sm"
                />
            </div>
            <p className="text-[10px] text-[var(--shield-text-muted)]">{MODE_SUMMARY[profile.mode]}</p>
            <p className="text-[10px] text-[var(--shield-text-muted)]">A second person or a phone in view always blacks the screen out immediately, in every mode.</p>
            {fleetManaged && <p className="text-[10px] text-[var(--color-text-muted)]">Look-away detection uses the strict settings required by Fleet on this device.</p>}
            {running && !fleetManaged && <p className="text-[10px] text-[var(--color-text-muted)]">Changes apply the next time Shield starts.</p>}

            <button type="button" className="flex w-full items-center justify-between cursor-pointer hover:opacity-80 transition-opacity"
                onClick={() => setShowFineTune(!showFineTune)} aria-expanded={showFineTune} aria-controls="privacy-shield-fine-tune">
                <span className="text-[10px] font-medium text-[var(--shield-text-muted)]">Fine tune</span>
                <Icon icon={showFineTune ? "chevron-up" : "chevron-down"} size={12} color="var(--shield-text-muted)" />
            </button>
            {showFineTune && (
                <div id="privacy-shield-fine-tune" className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                    <TuneSlider label="Turn tolerance" value={`${Math.round(profile.yawBlur * 100)}%`} {...LIMITS.yawBlur} current={profile.yawBlur} disabled={locked}
                        onChange={(v) => edit({ yawBlur: v })} />
                    <TuneSlider label="Look-away grace before blur" value={`${profile.lookAwayDelaySeconds}s`} {...LIMITS.lookAwayDelaySeconds} current={profile.lookAwayDelaySeconds} disabled={locked}
                        onChange={(v) => edit({ lookAwayDelaySeconds: v })} />
                    <TuneSlider label="Blur to blackout after" value={seconds(profile.blurToBlackoutSeconds)} {...LIMITS.blurToBlackoutSeconds} current={profile.blurToBlackoutSeconds} disabled={locked}
                        onChange={(v) => edit({ blurToBlackoutSeconds: v })} />
                    <TuneSlider label="Away from desk grace" value={seconds(profile.awayGraceSeconds)} {...LIMITS.awayGraceSeconds} current={profile.awayGraceSeconds} disabled={locked}
                        onChange={(v) => edit({ awayGraceSeconds: v })} />
                    <TuneSlider label="Full-turn grace (e.g. second monitor)" value={seconds(profile.fullTurnGraceSeconds)} {...LIMITS.fullTurnGraceSeconds} current={profile.fullTurnGraceSeconds} disabled={locked}
                        onChange={(v) => edit({ fullTurnGraceSeconds: v })} />
                    <TuneSlider label="Frame-edge margin" value={`${(profile.edgeMargin * 100).toFixed(1)}%`} {...LIMITS.edgeMargin} current={profile.edgeMargin} disabled={locked}
                        onChange={(v) => edit({ edgeMargin: v })} />
                    <TuneSlider label="Unclear-face grace (frames)" value={`${profile.degenerateGraceFrames}`} {...LIMITS.degenerateGraceFrames} current={profile.degenerateGraceFrames} disabled={locked}
                        onChange={(v) => edit({ degenerateGraceFrames: v })} />
                    {presenceOnlyApplies && (
                        <div className="sm:col-span-2 flex items-center justify-between gap-2">
                            <span className="text-[11px] text-[var(--shield-text-subtle)]">Presence only: never blur while your face is in view</span>
                            <Switch checked={profile.presenceOnly} disabled={locked} aria-label="Presence only"
                                onChange={(e) => {
                                    const presenceOnly = e.currentTarget.checked;
                                    update(profile.mode === "relaxed" ? { ...profile, presenceOnly } : editShieldSensitivity(profile, { presenceOnly }));
                                }} />
                        </div>
                    )}
                </div>
            )}
        </div>
    );
}
