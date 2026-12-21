// src-tauri/commander-free/src/services/mod.rs
//
// ═══════════════════════════════════════════════════════════════════════
// SHARED SERVICES — utilities reused by 3+ feature modules
// ═══════════════════════════════════════════════════════════════════════
//
// Modules in this folder are *infrastructure*, not features. They expose
// ref-counted, subscriber-style APIs so feature modules can plug in
// without duplicating Win32 / `notify` / cron / etc. plumbing.
//
// Current modules:
//
//   - `keyboard_hook` — single WH_KEYBOARD_LL hook shared by
//     coercion-phrase (phrase matching) and any other keystroke
//     subscriber. Replaces the per-module duplicate that lived in
//     `coercion_phrase.rs`.
//
//   - `fs_watcher` — single `notify::RecommendedWatcher` per parent
//     directory, subscriber fan-out, shared by `ransomware_monitor`,
//     `downloads_watcher`.

pub mod fs_watcher;
pub mod keyboard_hook;
