// src/panels/privacy/LockdownWordsSection.tsx
//
// Lockdown Words — Compact section for safeguards grids.
//
// Stays minimal until expanded. Stored as SHA-256 only.

import { Icon, Button } from "@/components/ui/bp";
import { invoke } from "@tauri-apps/api/core";
import { useEffect, useRef, useState } from "react";
import useVisiblePolling from "../../hooks/useVisiblePolling";
import { showError, showSuccess } from "../../utils/toast";
import type { CoercionPhraseEntry } from "../../types/settings";
import { PanicKeywordIntro } from "./MonitorIntros";
import "./LockdownTriggerControls.css";

interface Props {
  isAdvanced: boolean;
  enabled: boolean;
  phrases: CoercionPhraseEntry[];
  onPatch: (patch: { enabled?: boolean; phrases?: CoercionPhraseEntry[] }) => void;
  /** Controlled expand for accordion behaviour in monitoring/safeguards grids. */
  expanded?: boolean;
  onExpandedChange?: (next: boolean) => void;
  /** Render without the outer card chrome (border/bg/pad) so it can sit as a
   *  block inside a shared "Triggers" card. */
  bare?: boolean;
}

export default function LockdownWordsSection({
  isAdvanced,
  enabled,
  phrases,
  onPatch,
  expanded: expandedProp,
  onExpandedChange,
  bare = false,
}: Props) {
  const [running, setRunning] = useState(false);
  const [expandedLocal, setExpandedLocal] = useState(false);
  const isControlled = expandedProp !== undefined && onExpandedChange !== undefined;
  const expanded = isControlled ? expandedProp! : expandedLocal;
  const setExpanded = (updater: boolean | ((v: boolean) => boolean)) => {
    const next = typeof updater === 'function' ? updater(expanded) : updater;
    if (isControlled) onExpandedChange!(next);
    else setExpandedLocal(next);
  };
  const [showIntro, setShowIntro] = useState(false);
  const [adding, setAdding] = useState(false);
  const [newLabel, setNewLabel] = useState("");
  const [newPhrase, setNewPhrase] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const unmountedRef = useRef(false);
  useEffect(() => {
    unmountedRef.current = false;
    return () => { unmountedRef.current = true; };
  }, []);

  useVisiblePolling(async () => {
    try {
      const r = await invoke<boolean>("lockdown_words_status");
      if (!unmountedRef.current) setRunning(r);
    } catch { /* ignore */ }
  }, 5_000);

  const onAdd = async () => {
    if (newPhrase.length < 6) {
      showError("Phrase must be at least 6 characters.");
      return;
    }
    setSubmitting(true);
    try {
      const entry = await invoke<CoercionPhraseEntry>("register_lockdown_words", {
        label: newLabel,
        plaintext: newPhrase,
      });
      onPatch({ phrases: [...phrases, entry] });
      setNewLabel("");
      setNewPhrase("");
      setAdding(false);
      showSuccess("Lockdown word registered.");
    } catch (err) {
      showError(`${err}`);
    } finally {
      setSubmitting(false);
    }
  };

  const onRemove = (hash: string) => {
    onPatch({ phrases: phrases.filter((p) => p.hash !== hash) });
  };

  const handleRegisterEnter = (event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key !== "Enter" || event.shiftKey || event.defaultPrevented) return;
    event.preventDefault();
    void onAdd();
  };

  return (
    <>
    <div
      className={bare ? "lockdown-trigger-block" : "rounded-lg border p-5 transition-colors"}
      style={bare ? undefined : {
        background: enabled ? 'var(--shield-bg-running)' : 'var(--shield-bg-idle)',
        borderColor: enabled ? 'rgba(0, 160, 255, 0.25)' : 'var(--color-border)',
      }}
    >
      <div className="lockdown-trigger-head">
        <Icon icon="chat" size={14} className="lockdown-trigger-icon" />
        <span className="lockdown-trigger-title">
          {isAdvanced ? "Lockdown Words (typed)" : "Lockdown Words"}
        </span>
        {enabled && running && (
          <span className="lockdown-trigger-status">Listening</span>
        )}
        <button type="button" className="lockdown-trigger-help" onClick={() => setShowIntro(true)} aria-label="How typed lockdown words work" title="How typed lockdown words work">?</button>
        <button
          type="button"
          role="switch"
          aria-checked={enabled}
          aria-label="Enable typed lockdown words"
          className={`lockdown-trigger-toggle ${enabled ? 'is-on' : ''}`}
          onClick={() => onPatch({ enabled: !enabled })}
        />
      </div>
      <p className="lockdown-trigger-desc">
        Trigger a silent lockdown by typing a secret phrase anywhere.
      </p>

      {enabled && (
        <div className="pt-2 mt-1 border-t border-[var(--shield-inner-border)]">
          <button
            type="button"
            className="flex items-center justify-between w-full cursor-pointer hover:opacity-80 transition-opacity"
            onClick={() => setExpanded(v => !v)}
            aria-label="Configure typed lockdown words"
            aria-expanded={expanded}
          >
            <span className="text-[10px] font-medium uppercase tracking-widest text-[var(--shield-text-muted)]">
              {phrases.length} registered phrases
            </span>
            <Icon
              icon={expanded ? "chevron-up" : "chevron-down"}
              size={12}
              color="var(--shield-text-muted)"
            />
          </button>

          {expanded && (
            <div className="mt-4 flex flex-col gap-3">
              <div className="flex items-center justify-between">
                <span className="text-[10px] font-medium uppercase tracking-widest text-[var(--shield-text-muted)]">
                  Phrases
                </span>
                {!adding && <button type="button" className="lockdown-trigger-action lockdown-trigger-action--add" onClick={() => setAdding(true)}><Icon icon="plus" size={10} /> Add phrase</button>}
              </div>

              {phrases.length === 0 ? (
                <p className="text-[11px] text-[var(--color-warning)] italic">
                  No phrases registered. Trigger is dormant.
                </p>
              ) : (
                <div className="flex flex-col gap-1">
                  {phrases.map((p) => (
                    <div
                      key={p.hash}
                      className="flex items-center justify-between gap-2 px-3 py-1.5 rounded bg-[var(--color-bg-secondary)] border border-[var(--shield-inner-border)]"
                    >
                      <span className="flex items-center gap-2 min-w-0">
                        <Icon icon="lock" size={11} color="var(--shield-text-muted)" />
                        <span className="text-[11px] text-[var(--shield-text-subtle)] font-medium truncate">
                          {p.label}
                        </span>
                        <span className="text-[10px] text-[var(--shield-text-muted)] font-mono">
                          · {p.length} chars
                        </span>
                      </span>
                      <Button
                        small
                        minimal
                        icon="cross"
                        onClick={() => onRemove(p.hash)}
                        aria-label={`Remove ${p.label}`}
                      />
                    </div>
                  ))}
                </div>
              )}

              <Button
                small
                minimal
                icon="bug"
                onClick={async () => {
                  try {
                    await invoke("test_fire_lockdown_words");
                    showSuccess("Test event fired.");
                  } catch (err) {
                    showError(`Test failed: ${err}`);
                  }
                }}
              >
                Test trigger (no destruction)
              </Button>
            </div>
          )}
        </div>
      )}

      {adding && (
        <div className="lockdown-trigger-form">
          <label>Label (visible to you only)
            <input className="lockdown-trigger-input" aria-label="Lockdown word label" value={newLabel} onChange={(e) => setNewLabel(e.currentTarget.value)} placeholder="e.g. Daily standup" onKeyDown={handleRegisterEnter} />
          </label>
          <label>Phrase (at least 6 characters)
            <input className="lockdown-trigger-input" aria-label="Lockdown secret phrase" value={newPhrase} onChange={(e) => setNewPhrase(e.currentTarget.value)} placeholder="Enter a secret phrase" onKeyDown={handleRegisterEnter} />
          </label>
          <span className="lockdown-trigger-desc">Only a hash is stored; the phrase is discarded immediately.</span>
          <div className="flex gap-2">
            <button type="button" className="lockdown-trigger-action lockdown-trigger-action--primary" onClick={onAdd} disabled={submitting}>{submitting ? "Adding…" : "Add phrase"}</button>
            <button type="button" className="lockdown-trigger-action" onClick={() => setAdding(false)} disabled={submitting}>Cancel</button>
          </div>
        </div>
      )}
    </div>
    <PanicKeywordIntro isOpen={showIntro} onClose={() => setShowIntro(false)} />
    </>
  );
}
