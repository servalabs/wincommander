#[path = "sidecar_deadlines.rs"]
mod deadlines;
#[path = "sidecar_vault_contract.rs"]
mod vault_contract;
use deadlines::DispatchFailure;

// src-tauri/src/sidecar.rs (commander-free crate)
// ═══════════════════════════════════════════════════════════════════════
// Pro-sidecar broker
// ═══════════════════════════════════════════════════════════════════════
//
// Spawns the WinCommander Pro binary on demand, performs the named-pipe
// handshake, and exposes a per-request dispatcher. Phase 7 establishes
// the wire transport; phase 6b/3b migrates the actual paid command
// implementations into Pro and routes requests through here.
//
// Lifecycle (per spawn):
//   1. Free creates a random pipe, spawns Pro with only the pipe name, and
//      records the returned PID.
//   2. After connect, Free binds the pipe client to that PID and independently
//      verifies the process image identity and hash before disclosing a token.
//   3. Free sends the random token in Hello; Pro validates and echoes it.
//   4. dispatch() writes Requests, awaits Responses keyed by request_id.
//   5. close() sends Bye and waits for the child to exit (with a short
//      kill timeout if Pro misbehaves).
//
// Today this module exposes a single Tauri command, `test_pro_handshake`,
// which spawns Pro, does the handshake, and returns success or the error
// reason. It's a smoke-test surface for phase 7b verification — phase 8
// replaces it with the proper install-aware spawn flow.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
// tokio::process::Command exposes creation_flags() as an inherent method
// on Windows — no `use std::os::windows::process::CommandExt` needed.

use tauri::{AppHandle, Emitter};
use tokio::io::WriteHalf;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, Mutex, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use zeroize::{Zeroize, Zeroizing};
use wincmd_shared::{
    hello_from_free, read_envelope, write_envelope, Envelope, ErrorReply, Notification, Request,
    Response, PROTOCOL_VERSION,
};

// ═══════════════════════════════════════════════════════════════════════
// AppHandle for Pro → Free notifications
// ═══════════════════════════════════════════════════════════════════════
//
// Paid Rust modules used to call `app.emit("decoy-accessed", payload)`
// directly because they lived in commander-free and had an AppHandle in
// hand. After phase-6b they live in commander-pro, which has no Tauri
// context. Instead Pro sends an `Envelope::Notification(Notification)`
// over the IPC pipe, and Free's per-session reader task re-emits it
// here. The reader needs an AppHandle to call .emit() on — we keep one
// in a global slot set during Tauri `setup()`.
//
// Notifications received before `set_app_handle()` has fired (a rare
// race during startup) are logged and dropped; the reader doesn't
// queue them, because the dropped notifications would arrive after
// any subscribing UI is already mounted.

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// Install the global AppHandle used by per-session reader tasks to
/// emit Pro-originated notifications. Call once from Tauri's setup().
/// Subsequent calls are no-ops (OnceLock semantics).
pub fn set_app_handle(handle: AppHandle) {
    let _ = APP_HANDLE.set(handle);
}

/// The global AppHandle, if `set_app_handle` has run. Used by handle-less code
/// paths (e.g. the settings write choke point) that need to emit an event or
/// spawn an app-scoped task.
pub fn app_handle() -> Option<AppHandle> {
    APP_HANDLE.get().cloned()
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Per-call timeout: how long Free will wait for one Response from Pro
/// before declaring the dispatch dead and dropping the session. Most
/// paid commands return well under a second; the long tail is
/// Clear-EventLogs (which iterates every Windows event log and can
/// run 60s+ on a busy machine), analysis scans, and evidence-audit
/// clearers.
///
/// Was 30s — too tight for Clear-EventLogs under cascade load, where
/// the user reported "Pro response timeout" mid-cascade and the step
/// silently re-ran on a fresh session, doubling the work. 120s is
/// generous enough to absorb the slowest realistic paid command
/// without retry, while still surfacing a genuinely-stuck Pro
/// (deadlock, blocked PowerShell child, OS swap-storm) as an error
/// within a reasonable wall-clock for the user.
const SESSION_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_STAGE_TIMEOUT: Duration = Duration::from_secs(2);

fn shutdown_signal() -> &'static tokio::sync::watch::Sender<bool> {
    static SIGNAL: OnceLock<tokio::sync::watch::Sender<bool>> = OnceLock::new();
    SIGNAL.get_or_init(|| tokio::sync::watch::channel(false).0)
}
/// A scrub is declared stuck only after this long without a `scrub-progress`
/// tick; Pro bounds each file's metadata tools, so a big folder runs for as long
/// as files keep finishing. Scrub failures never use the generic retry path
/// because Pro may already have changed staged files.
const METADATA_SCRUB_REQUEST_TIMEOUT: Duration = Duration::from_secs(210);
// An earlier scrub keeps running after its dialog closes; queue behind it, not forever.
const SCRUB_ADMISSION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Stego operations copy the complete encrypted container byte-for-byte. An
/// NTFS volume can be many gigabytes, so the normal interactive timeout would
/// kill a healthy copy mid-transfer and may cause a duplicate retry.
const STEGO_TRANSFER_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// A Fleet-lab enrollment pass is one-use.  Bound its IPC wait more tightly
/// than a normal GUI operation and never replay it after a timeout.
const FLEET_LAB_JOIN_TIMEOUT: Duration = Duration::from_secs(45);
// The service bounds its broker at 120 seconds; leave time for cleanup and
// return an unknown outcome rather than waiting forever or replaying a mount.
const VAULT_MUTATION_TIMEOUT: Duration = Duration::from_secs(180);
/// The browser clear overwrites every cache and storage file before deleting it;
/// a profile with a large cache took longer than the standard 120 s and kept
/// running after the UI had already reported an unknown outcome.
const BROWSER_CLEANUP_TIMEOUT: Duration = Duration::from_secs(15 * 60);

fn is_vault_mount_mutation(feature_id: &str) -> bool {
    [
        &["Mount-~", "Encryption~", "Volume~"][..],
        &["Mount-~", "Encrypted~", "Volume~"][..],
        &["Dismount-~", "Encryption~", "Volume~"][..],
        &["Dismount-~", "Encrypted~", "Volume~"][..],
        &["Dismount-~", "AllEncryption~", "Volumes~"][..],
        &["Dismount-~", "AllEncrypted~", "Volumes~"][..],
        &["Set-~", "EncryptionVolume~", "Password~"][..],
    ]
    .iter()
    .any(|parts| crate::command_strings::matches_parts(feature_id, parts))
}

fn request_timeout_for(feature_id: &str, args: &serde_json::Value) -> Option<Duration> {
    if backup::matches(feature_id) { return Some(STEGO_TRANSFER_TIMEOUT); }

    // The password probe sweeps both headers, as long as a wrong password in a change; replaying it is harmless.
    if is_vault_mount_mutation(feature_id)
        || crate::command_strings::matches_parts(feature_id, &["Test-~", "EncryptionVolume~", "Password~"])
    {
        return Some(VAULT_MUTATION_TIMEOUT);
    }
    match feature_id {
        "Create-StegoMp4"
        | "Extract-StegoMp4"
        | "Attach-StegoContainer"
        | "Restore-StegoContainer"
        | "Refresh-StegoContainer" => Some(STEGO_TRANSFER_TIMEOUT),
        // Outlasts the service's own size-scaled limit so its timeout is reported first.
        "Create-DualVolume" | "Create-EncryptionVolume" => Some(
            wincmd_shared::vault_create_budget::desktop_timeout(
                wincmd_shared::vault_create_budget::size_mib_from_args(args),
            ),
        ),
        "scrub_metadata_paths" => Some(METADATA_SCRUB_REQUEST_TIMEOUT),
        "Clear-BrowserFootprints" => Some(BROWSER_CLEANUP_TIMEOUT),
        "fleet_lab_join" => Some(FLEET_LAB_JOIN_TIMEOUT),
        _ => Some(SESSION_REQUEST_TIMEOUT),
    }
}

/// How long Free will wait on each handshake stage (pipe.connect, Hello
/// write, Hello read). Pro mirrors this with its own read-side timeout.
///
/// Was 5s — too tight under cascade load. The lockdown cascade fires
/// 25+ paid commands in parallel, and Pro spawn on Windows can be
/// 1–2s under AV scanning. With 4 simultaneous spawns the slowest
/// child commonly exceeds 5s between connecting and exchanging the
/// first frame, surfacing as "Hello write: pipe is being closed
/// (os error 232)" once Pro's read times out and the child exits.
///
/// 30s is generous enough to absorb the worst-case AV-scanned spawn
/// tail without making genuinely-stuck pipes hang the UI for too long.
/// Pair with Pro's HANDSHAKE_TIMEOUT (also 30s) — they must agree.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Windows shows its own modal error when the loader cannot start Pro (for
/// example, a damaged binary or a missing CRT). A burst of background probes
/// must not turn that one failure into a wall of OS dialogs. Serialize fresh
/// launches and suppress new attempts briefly after any failed handshake.
const PRO_SPAWN_FAILURE_COOLDOWN: Duration = Duration::from_secs(60);
static PRO_SPAWN_GATE: OnceLock<Mutex<()>> = OnceLock::new();
static PRO_SPAWN_RETRY_AFTER: OnceLock<std::sync::Mutex<Option<Instant>>> = OnceLock::new();
static PRO_SPAWN_IS_HEALTHY: AtomicBool = AtomicBool::new(false);

fn pro_spawn_gate() -> &'static Mutex<()> {
    PRO_SPAWN_GATE.get_or_init(|| Mutex::new(()))
}

fn pro_spawn_retry_after() -> &'static std::sync::Mutex<Option<Instant>> {
    PRO_SPAWN_RETRY_AFTER.get_or_init(|| std::sync::Mutex::new(None))
}

fn pro_spawn_cooldown_error(now: Instant, retry_after: Option<Instant>) -> Option<String> {
    let retry_after = retry_after?;
    if now >= retry_after {
        return None;
    }
    let remaining = retry_after.duration_since(now);
    Some(format!(
        "Pro could not start. Further launch attempts are paused for {} seconds after the last failure.",
        remaining.as_secs().max(1)
    ))
}

fn clear_pro_spawn_cooldown() {
    if let Ok(mut retry_after) = pro_spawn_retry_after().lock() {
        *retry_after = None;
    }
}

fn record_pro_spawn_failure() {
    if let Ok(mut retry_after) = pro_spawn_retry_after().lock() {
        *retry_after = Some(Instant::now() + PRO_SPAWN_FAILURE_COOLDOWN);
    }
}

fn current_pro_spawn_cooldown_error() -> Option<String> {
    let retry_after = pro_spawn_retry_after().lock().ok().and_then(|value| *value);
    pro_spawn_cooldown_error(Instant::now(), retry_after)
}

// F-3 — Pro binary hash pinning.
//
// Pro hashes itself at startup (commander-pro/src/main.rs) and ships the
// SHA-256 in its Hello ack. Until this landing the value was logged but
// never compared, so even a locally-swapped wincommander-pro.exe was
// trusted as long as it implemented the wire protocol — Pro is the
// privileged side (RDP credentials, lockdown, dismount). The audit
// tracked this as finding F-3.
//
// Accepted hashes are injected at build time via env vars:
//   WINCMD_PRO_SHA256_CURRENT   — sha256 of the current release binary
//   WINCMD_PRO_SHA256_PREVIOUS  — kept across one release for graceful upgrade
//
// In release builds the release workflow MUST set CURRENT (PREVIOUS is
// optional). When neither is set, debug builds stay permissive for local
// commander-pro siblings; release builds fail closed so a bad release
// pipeline cannot silently ship with F-3 disabled.
const ACCEPTED_PRO_SHA256_CURRENT: Option<&str> = option_env!("WINCMD_PRO_SHA256_CURRENT");
const ACCEPTED_PRO_SHA256_PREVIOUS: Option<&str> = option_env!("WINCMD_PRO_SHA256_PREVIOUS");

pub(crate) fn pro_hash_is_accepted(actual: &str) -> bool {
    let matches = |expected: Option<&str>| -> bool {
        expected
            .map(|e| !e.trim().is_empty() && e.trim().eq_ignore_ascii_case(actual))
            .unwrap_or(false)
    };
    matches(ACCEPTED_PRO_SHA256_CURRENT) || matches(ACCEPTED_PRO_SHA256_PREVIOUS)
}

/// Development builds deliberately allow a locally-built Pro sidecar whose
/// release pin has not been generated. Keep this plainly successful and at
/// info level: it is expected development state, not an integrity warning.
fn debug_pro_hash_bypass_message(actual: &str) -> String {
    format!(
        "[Sidecar] Debug build: Pro hash pinning is intentionally bypassed; local sidecar handshake accepted (hash {}).",
        if actual.is_empty() { "<empty>" } else { actual }
    )
}

fn verify_pro_binary_hash(actual: &str) -> Result<(), String> {
    // Debug builds skip hash pinning entirely — .pro_hash may be stale during local dev.
    if cfg!(debug_assertions) && !cfg!(feature = "experimental-pq-pro-release") {
        crate::log_message("info", &debug_pro_hash_bypass_message(actual));
        return Ok(());
    }

    if actual.is_empty() {
        return Err(
            "Pro did not report a binary hash in Hello ack (handshake refused)".to_string(),
        );
    }

    // Path A: compile-time pinned hash (primary gate — set by tools/hash-pro.ts at build time).
    if !cfg!(feature = "experimental-pq-pro-release") && pro_hash_is_accepted(actual) {
        return Ok(());
    }

    // Newer Pro releases may be accepted offline when the persisted metadata
    // contains an independently signed manifest binding the exact binary hash.
    if crate::pro_install::install_metadata_has_hash(actual)
        && crate::pro_install::compute_install_path_sha256()
            .map(|h| h.eq_ignore_ascii_case(actual))
            .unwrap_or(false)
    {
        crate::log_message(
            "info",
            &format!(
                "[Sidecar] Pro accepted via signed release metadata (hash {})",
                actual
            ),
        );
        return Ok(());
    }

    // Neither compile-time hash nor install metadata matched.
    let configured = ACCEPTED_PRO_SHA256_CURRENT
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || ACCEPTED_PRO_SHA256_PREVIOUS
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

    if !configured {
        return Err(
            "Pro binary hash verification is not configured in this release build \
             (WINCMD_PRO_SHA256_CURRENT missing) and no signed install metadata matched; \
             update Free and reinstall Pro from settings."
                .to_string(),
        );
    }

    // Tamper hook: binary mismatch detected — best-effort, never panic/block.
    {
        let hook_args = serde_json::json!({ "signal": "binary_mismatch" });
        tauri::async_runtime::spawn(async move {
            crate::argus::record_tamper_event_hook(hook_args).await;
        });
    }
    Err(format!(
        "Pro binary hash {} is not in the accepted set — refuse handshake. \
         Update Free, then reinstall Pro from Settings → Pro.",
        actual
    ))
}

// Monotonic per-process request id. Pro echoes it back in the Response
// so multiple in-flight calls can be demuxed.
static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

fn next_request_id() -> u64 {
    NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed)
}

// ── Pro session pool (phase 9c — true parallel paid dispatch) ────
//
// Each Pro child speaks a single-stream wire protocol on its own pipe —
// one request, one response, sequentially. To get genuine parallelism
// for things like the lockdown cascade (which fans out 25+ paid
// commands), we keep a pool of N Pro children, each with their own
// pipe. `dispatch_paid_command` checks a session out of the pool, runs
// the round-trip, and returns the session to the pool when done.
// Concurrent dispatches each grab a different session and run in true
// parallel. A semaphore caps total concurrency at POOL_CAPACITY so we
// never spawn more than that many Pro children.
//
// This replaces the previous "single session behind a Mutex" design,
// which serialised every paid call regardless of how many futures the
// orchestrator launched concurrently — the cascade UI's parallel
// overlay was a lie because the IPC bottleneck was real. With the
// pool, the cascade actually runs in parallel up to POOL_CAPACITY
// sessions wide, and the wall-clock matches what the UI shows.
//
// Keep one normal worker per desktop session. This preserves the Windows user
// boundary and avoids turning every signed-in user into four resident Pro
// processes. Paid requests queue on that worker; a genuine machine-wide task
// belongs in the supervised service, not in another user's desktop child.
//
// On EOF / error the broken session is dropped; the next dispatch
// transparently respawns into the pool. Bye is sent best-effort to
// every pooled session during process shutdown via `close_pro_session`.

const POOL_CAPACITY: usize = 1;

// Worker processes are deliberately kept briefly so bursty paid actions can
// reuse their verified pipes. They must not become permanent background
// processes after the work ends.
const PRO_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const PRO_POOL_REAP_INTERVAL: Duration = Duration::from_secs(15);
static PRO_POOL_REAPER_STARTED: AtomicBool = AtomicBool::new(false);

/// Per-session table of dispatchers awaiting a Response/Error keyed by
/// `request_id`. The reader task removes an entry when it finds the
/// matching reply and sends down the oneshot. Dispatchers that time
/// out remove their own entry so a late reply finds nothing and is
/// dropped harmlessly. On reader exit the map is cleared, which drops
/// every sender and surfaces a `RecvError` to any pending dispatchers.
type InflightMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value, String>>>>>;

pub struct ProSession {
    vault_runtime_version: Option<u32>,
    /// Write half of the named pipe — owned by dispatch (only writes).
    ///
    /// The authenticated Free-owned forensic collector is the sole exception:
    /// a verified Pro agent can request one fixed read-only projection and the
    /// Free reader writes its signed reply on this same half.  The mutex keeps
    /// that reply ordered with ordinary Free -> Pro requests.
    write: Arc<Mutex<WriteHalf<NamedPipeServer>>>,
    child: Child,
    session_token: String,
    /// Shared with the reader task — dispatch inserts a sender keyed by
    /// `request_id` before writing; reader removes + signals when the
    /// matching reply arrives.
    inflight: InflightMap,
    /// Ticks on every `scrub-progress` notification this worker sends.
    scrub_progress: tokio::sync::watch::Receiver<()>,
    /// Handle to the per-session reader task. Wrapped in `Option` so
    /// `Drop` can `.take()` and abort it without `mem::replace`.
    reader: Option<JoinHandle<()>>,
    /// Tasks draining Pro's stdout/stderr into the unified log (source `pro`).
    /// They self-terminate on EOF when the child dies, but are aborted on Drop
    /// for tidiness. Draining is also what stops Pro blocking on a full pipe.
    log_drains: Vec<JoinHandle<()>>,
}

struct PooledProSession {
    session: ProSession,
    idle_until: Instant,
}

impl Drop for ProSession {
    fn drop(&mut self) {
        self.session_token.zeroize();
        // Abort the reader task so it stops polling the read half once
        // the session goes away. Reader normally exits on its own when
        // the pipe closes (Bye + child kill in `close_pro_session`, or
        // child OOM/crash) — Drop's abort is the belt-and-suspenders
        // path for unexpected session disposal (broken-transport branch
        // in dispatch_paid_command, panic unwinding, etc).
        if let Some(handle) = self.reader.take() {
            handle.abort();
        }
        for handle in self.log_drains.drain(..) {
            handle.abort();
        }
    }
}

/// Drain a child stdout/stderr stream line-by-line into the unified log,
/// tagged `source=pro`. Reading the line is what drains the OS pipe buffer —
/// a piped-but-unread stream eventually blocks Pro mid-session — so we read
/// every line and only then (if logging is enabled) persist it. Level is
/// inferred from the text (Approach A). The task ends on EOF / read error.
fn spawn_log_drain<R>(reader: Option<R>) -> Option<JoinHandle<()>>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let reader = reader?;
    Some(tokio::spawn(async move {
        use tokio::io::AsyncBufReadExt;
        let mut lines = tokio::io::BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            crate::log_message_src(crate::infer_pro_level(line), crate::LOG_SRC_PRO, line);
        }
    }))
}

/// Notification sink — what the reader does with a verified
/// `Envelope::Notification`. Production wires this to `AppHandle::emit`;
/// tests wire it to a channel so they can assert what was emitted
/// without needing a Tauri context.
type NotificationSink = Box<dyn Fn(String, serde_json::Value) + Send + Sync>;

/// A fixed read-only reverse request a verified Pro Fleet agent may make to Free.
/// Keeping this identifier and its category list closed prevents the sidecar
/// pipe from becoming a general local-command RPC surface.
const FREE_FORENSIC_PROJECTION_FEATURE: &str = "free.system_cleanup.forensic_projection";
const FREE_FLEET_CONTACT_FEATURE: &str = "free.fleet.contact_observation";

fn fleet_forensic_projection_category(args: &serde_json::Value) -> Result<&'static str, String> {
    let object = args
        .as_object()
        .ok_or_else(|| "collector arguments must be an object".to_string())?;
    if object.len() != 2 {
        return Err("collector accepts only category and fixed full_detail fields".to_string());
    }
    let category = object
        .get("category")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "collector category is required".to_string())?;
    if object
        .get("full_detail")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err("collector requires the fixed full_detail marker".to_string());
    }
    crate::backend::fleet_forensic_projection_category(category)
        .map(|allowed| allowed.id)
        .ok_or_else(|| "collector category is not allowed".to_string())
}

async fn respond_to_free_request(
    request: Request,
    session_token: Zeroizing<String>,
    writer: Arc<Mutex<WriteHalf<NamedPipeServer>>>,
) -> bool {
    let request_id = request.request_id;
    let error_kind = if request.feature_id == crate::fleet_local_arming::FEATURE_ID {
        "local_arming_refused"
    } else {
        "free_collector_refused"
    };
    let response = async {
        if request.feature_id == FREE_FLEET_CONTACT_FEATURE {
            crate::license::require_service_feature("fleet")?;
            return crate::svc_client::call("svc.fleet.contact_observation", request.args).await;
        }
        if request.feature_id == crate::fleet_local_arming::FEATURE_ID {
            crate::license::require_service_feature("fleet")?;
            let settings = crate::settings::read_settings()
                .map_err(|_| "local_arming_settings_unavailable".to_string())?;
            return crate::fleet_local_arming::evaluate(
                &request.args,
                crate::fleet_local_arming::OwnerSettings {
                    device_id: &settings.device_id,
                    fleet_enabled: settings.app.fleet.enabled,
                    dispatch_enabled: settings.app.fleet.dispatch,
                    signing_key_pub: &settings.app.fleet.signing_key_pub,
                    enabled: settings.ideal.privacy.self_destruct.enabled,
                },
            );
        }
        if request.feature_id != FREE_FORENSIC_PROJECTION_FEATURE {
            return Err("reverse IPC feature is not allowed".to_string());
        }
        crate::license::require_service_feature("fleet")?;
        let category = fleet_forensic_projection_category(&request.args)?;
        crate::backend::run_fleet_forensic_projection(category, true).await
    }
    .await;

    let envelope = match response {
        Ok(result) => Envelope::Response(Response { request_id, result }),
        Err(message) => Envelope::Error(ErrorReply {
            request_id,
            kind: error_kind.to_string(),
            // The Free runner returns only its bounded category-level failure
            // vocabulary. Preserve it so Fleet can distinguish a disabled
            // module, timeout, malformed table, and collector refusal without
            // exposing an exception, path, or account name.
            message,
        }),
    }
    .sign(&session_token);

    if let Err(error) = deadlines::write_frame(&writer, &envelope, WRITE_TIMEOUT).await {
        crate::log_message(
            "warn",
            &format!("[ProReader] failed to reply to Free request: {error}"),
        );
        return false;
    }
    true
}

/// Per-session reader loop. Reads framed envelopes off the pipe,
/// verifies the HMAC tag with the session token, and routes:
///   - `Notification` → `on_notification(event, payload)`.
///   - `Response(id)` / `Error(id)` → look up the dispatcher's sender
///     in `inflight` and signal it with the result.
///   - `Hello` / `Bye` / `Signed` / `Request` from Pro → log and drop
///     (these are protocol mistakes; we don't want a buggy peer to
///     wedge the reader).
///
/// Exits on EOF / I/O error / Bye. Clears `inflight` on exit so any
/// pending dispatcher's `recv().await` resolves to `RecvError`,
/// triggering the transport-error retry path in
/// `dispatch_paid_command`.
///
/// Generic over the read half so tests can drive the loop with a
/// `tokio::io::DuplexStream` instead of a real named pipe.
async fn reader_loop<R>(
    mut read_half: R,
    inflight: InflightMap,
    session_token: Zeroizing<String>,
    on_notification: NotificationSink,
    free_forensic_writer: Option<Arc<Mutex<WriteHalf<NamedPipeServer>>>>,
    fleet_contact_allowed: bool,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    loop {
        let raw = match read_envelope(&mut read_half).await {
            Ok(e) => e,
            Err(e) => {
                crate::log_message(
                    "info",
                    &format!("[ProReader] pipe closed / read error, exiting: {}", e),
                );
                break;
            }
        };

        // Post-handshake Pro→Free traffic is always Signed (matches the
        // dispatch_request guarantee). Reject anything else as a
        // protocol break — refusing it here is safer than guessing.
        let env = match raw.verify_and_unwrap(&session_token) {
            Ok(env) => env,
            Err(reason) => {
                crate::log_message(
                    "warn",
                    &format!("[ProReader] dropping unverifiable frame: {}", reason),
                );
                continue;
            }
        };

        match env {
            Envelope::Response(Response { request_id, result }) => {
                if let Some(tx) = inflight.lock().await.remove(&request_id) {
                    let _ = tx.send(Ok(result));
                } else {
                    // Late reply — dispatcher already timed out. Drop quietly.
                    crate::log_message(
                        "debug",
                        &format!(
                            "[ProReader] late Response for request_id={} (dispatcher gone)",
                            request_id
                        ),
                    );
                }
            }
            Envelope::Error(ErrorReply {
                request_id,
                kind,
                message,
            }) => {
                if let Some(tx) = inflight.lock().await.remove(&request_id) {
                    let _ = tx.send(Err(format!("[pro:{}] {}", kind, message)));
                } else {
                    crate::log_message(
                        "debug",
                        &format!(
                            "[ProReader] late Error for request_id={} kind={} (dispatcher gone)",
                            request_id, kind
                        ),
                    );
                }
            }
            Envelope::Notification(Notification { event, payload }) => {
                on_notification(event, payload);
            }
            Envelope::Bye => {
                crate::log_message("debug", "[ProReader] received Bye from Pro, exiting");
                break;
            }
            Envelope::Hello(_) => {
                crate::log_message(
                    "warn",
                    "[ProReader] unexpected Hello mid-session — ignoring",
                );
            }
            Envelope::Request(request) => {
                let Some(writer) = free_forensic_writer.clone() else {
                    crate::log_message(
                        "warn",
                        "[ProReader] reverse Request is unavailable on this session",
                    );
                    continue;
                };
                if request.feature_id == FREE_FLEET_CONTACT_FEATURE && fleet_contact_allowed {
                    // Never hold the reader while a service call or its disk I/O is pending.
                    // Only one observation request per process may be in flight.
                    let token = session_token.clone();
                    let is_offer = request.args.get("operation").and_then(serde_json::Value::as_str) == Some("offer");
                    let work = async move {
                        let _ = respond_to_free_request(request, token, writer).await;
                    };
                    if is_offer { crate::fleet_contact_relay::try_spawn_offer(work); }
                    else { crate::fleet_contact_relay::try_spawn(work); }
                    continue;
                }
                if request.feature_id != FREE_FORENSIC_PROJECTION_FEATURE
                    && request.feature_id != crate::fleet_local_arming::FEATURE_ID
                {
                    crate::log_message(
                        "warn",
                        "[ProReader] rejected non-allowlisted reverse Request from Pro",
                    );
                    continue;
                }
                let token = session_token.clone();
                // Box this arm because the local collector uses the backend
                // runner, which also contains the ordinary Pro-dispatch path.
                // The box breaks that otherwise-recursive async future type.
                if !Box::pin(respond_to_free_request(request, token, writer)).await {
                    break;
                }
            }
            Envelope::Signed(_) => {
                // verify_and_unwrap already produced a non-Signed
                // variant; reaching this arm means double-wrapping,
                // which Envelope::sign explicitly refuses.
                crate::log_message("warn", "[ProReader] dropped double-signed frame");
            }
        }
    }
    // Drain pending dispatchers so they unblock with RecvError instead
    // of waiting until their per-call timeout fires.
    inflight.lock().await.clear();
}

/// Free pool of idle Pro sessions ready for reuse. Sessions are
/// pushed back here when their dispatch completes successfully.
fn pro_session_pool() -> &'static Mutex<Vec<PooledProSession>> {
    static POOL: OnceLock<Mutex<Vec<PooledProSession>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(Vec::with_capacity(POOL_CAPACITY)))
}

fn pool_session_is_expired(now: Instant, idle_until: Instant) -> bool {
    now >= idle_until
}

fn pooled_child_is_running(session: &mut ProSession) -> bool {
    match session.child.try_wait() {
        Ok(None) => true,
        Ok(Some(status)) => {
            crate::log_message(
                "info",
                &format!("[ProPool] discarding exited idle worker: {status}"),
            );
            false
        }
        Err(error) => {
            crate::log_message(
                "warn",
                &format!("[ProPool] discarding unreadable idle worker: {error}"),
            );
            false
        }
    }
}

async fn stop_pro_session(mut session: ProSession) {
    // A worker has no durable state. Sending Bye gives a cooperative Pro a
    // chance to close its pipe; kill_on_drop remains the final backstop.
    deadlines::shutdown(
        deadlines::write_frame(&session.write, &Envelope::Bye, SHUTDOWN_STAGE_TIMEOUT),
        || async {
            let _ = session.child.start_kill();
            let _ = session.child.wait().await;
        },
        SHUTDOWN_STAGE_TIMEOUT,
    )
    .await;
}

async fn stop_pro_sessions(sessions: Vec<ProSession>) {
    for session in sessions {
        stop_pro_session(session).await;
    }
}

fn drain_pro_session_pool(
    pool: &mut Vec<PooledProSession>,
    take_one: bool,
) -> (Option<ProSession>, Vec<ProSession>) {
    let now = Instant::now();
    let mut session = None;
    let mut reusable = Vec::with_capacity(pool.len());
    let mut retired = Vec::new();

    for mut entry in std::mem::take(pool) {
        if pool_session_is_expired(now, entry.idle_until)
            || !pooled_child_is_running(&mut entry.session)
        {
            retired.push(entry.session);
        } else if take_one && session.is_none() {
            session = Some(entry.session);
        } else {
            reusable.push(entry);
        }
    }
    *pool = reusable;
    (session, retired)
}

async fn take_pooled_pro_session() -> Option<ProSession> {
    let (session, retired) = {
        let mut pool = pro_session_pool().lock().await;
        drain_pro_session_pool(&mut pool, true)
    };
    stop_pro_sessions(retired).await;
    session
}

async fn reap_idle_pro_sessions() {
    let retired = {
        let mut pool = pro_session_pool().lock().await;
        let (_, retired) = drain_pro_session_pool(&mut pool, false);
        retired
    };
    stop_pro_sessions(retired).await;
}

fn start_pro_pool_reaper() {
    if PRO_POOL_REAPER_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    tokio::spawn(async {
        loop {
            tokio::time::sleep(PRO_POOL_REAP_INTERVAL).await;
            reap_idle_pro_sessions().await;
        }
    });
}

async fn return_pro_session_to_pool(session: ProSession) {
    if *shutdown_signal().borrow() {
        stop_pro_session(session).await;
        return;
    }
    let excess = {
        let mut pool = pro_session_pool().lock().await;
        if *shutdown_signal().borrow() {
            drop(pool);
            stop_pro_session(session).await;
            return;
        }
        pool.push(PooledProSession {
            session,
            idle_until: Instant::now() + PRO_POOL_IDLE_TIMEOUT,
        });
        if pool.len() > POOL_CAPACITY {
            Some(pool.remove(0).session)
        } else {
            None
        }
    };
    if let Some(session) = excess {
        stop_pro_session(session).await;
    }
    start_pro_pool_reaper();
}

/// Caps the total number of in-flight paid dispatches at POOL_CAPACITY.
/// A dispatch that arrives when all permits are held waits FIFO until
/// another finishes — the same wait the old single-session mutex would
/// have produced, just spread across more parallel slots.
fn pool_semaphore() -> &'static Semaphore {
    static SEM: OnceLock<Semaphore> = OnceLock::new();
    SEM.get_or_init(|| Semaphore::new(POOL_CAPACITY))
}

/// Holds dispatch admission and the agent slot for the entire search cleanup.
/// Existing long-lived agents may host monitors; never stop them implicitly.
#[cfg(all(windows, feature = "experimental-encrypted-search"))]
pub(crate) struct ProSearchQuiescence {
    _workers: tokio::sync::SemaphorePermit<'static>,
    _scrub: tokio::sync::SemaphorePermit<'static>,
    _backup: tokio::sync::SemaphorePermit<'static>,
    _agent: tokio::sync::MutexGuard<'static, Option<ProSession>>,
}

#[cfg(all(windows, feature = "experimental-encrypted-search"))]
async fn acquire_search_worker_permits(semaphore: &Semaphore, budget: Duration) -> Result<tokio::sync::SemaphorePermit<'_>, String> {
    timeout(budget, semaphore.acquire_many(POOL_CAPACITY as u32)).await
        .map_err(|_| "Pro is busy; search cleanup remains pending.".to_string())?
        .map_err(|_| "Pro is unavailable; search cleanup remains pending.".to_string())
}

/// Drain only idle workers after all paid dispatches finish. New dispatches and
/// agent starts remain blocked until the returned guard is dropped. A running
/// agent is preserved because it may own live user monitors. A separate Pro or
/// broker process remains protected by the OS search fence and may still cause
/// cleanup to fail safely and retry later.
#[cfg(all(windows, feature = "experimental-encrypted-search"))]
pub(crate) async fn quiesce_idle_pro_for_search() -> Result<ProSearchQuiescence, String> {
    let backup = backup::admit().map_err(|_| "A Pro backup is active; search cleanup remains pending.".to_string())?;
    let scrub = scrub::admit(ADMISSION_TIMEOUT).await
        .map_err(|_| "A metadata scrub is running; search cleanup remains pending.".to_string())?;
    let workers = acquire_search_worker_permits(pool_semaphore(), ADMISSION_TIMEOUT).await?;
    let agent = timeout(ADMISSION_TIMEOUT, agent_session_slot().lock()).await
        .map_err(|_| "Pro monitoring is busy; search cleanup remains pending.".to_string())?;
    if agent.is_some() {
        return Err("Pro monitoring is active; search cleanup remains pending until it stops.".into());
    }
    let sessions = {
        let mut pool = timeout(SHUTDOWN_STAGE_TIMEOUT, pro_session_pool().lock()).await
            .map_err(|_| "Pro workers are busy; search cleanup remains pending.".to_string())?;
        std::mem::take(&mut *pool)
    };
    stop_pro_sessions(sessions.into_iter().map(|entry| entry.session).collect()).await;
    Ok(ProSearchQuiescence { _workers: workers, _scrub: scrub, _backup: backup, _agent: agent })
}

/// Compute a Windows named-pipe path from a random suffix. The
/// `\\.\pipe\` prefix is required by the OS; we add a `wincmd-pro-`
/// component so the pipe is greppable in tools like Process Explorer.
fn random_pipe_name() -> Result<String, String> {
    // 16 hex chars = 64 bits of randomness — collision-free for any
    // realistic spawn rate.
    let mut buf = [0u8; 8];
    getrandom_bytes(&mut buf)?;
    let suffix: String = buf.iter().map(|b| format!("{:02x}", b)).collect();
    Ok(format!(r"\\.\pipe\wincmd-pro-{}", suffix))
}

fn random_session_token() -> Result<String, String> {
    let mut buf = [0u8; 32];
    getrandom_bytes(&mut buf)?;
    Ok(buf.iter().map(|b| format!("{:02x}", b)).collect())
}

// CSPRNG-backed: the session token is the HMAC key and the sole secret
// authenticating every frame on the per-session pipe. A time+PID LCG (the old
// v1) was locally predictable, letting a same-machine attacker forge signed
// frames to the privileged Pro peer. SysRng pulls from the OS CSPRNG
// (BCryptGenRandom on Windows) — same source datastore.rs uses for keys/nonces.
fn getrandom_bytes(buf: &mut [u8]) -> Result<(), String> {
    use rand::{rngs::SysRng, TryRng};
    SysRng.try_fill_bytes(buf).map_err(|_| "sidecar randomness unavailable".to_string())
}

/// Result returned to the frontend `test_pro_handshake` command.
#[derive(serde::Serialize)]
pub struct HandshakeResult {
    pub ok: bool,
    pub pipe: Option<String>,
    pub pro_version: Option<String>,
    pub binary_hash: Option<String>,
    pub error: Option<String>,
}

/// Resolve the path to wincommander-pro.exe. Prefers the install path
/// under `%ProgramData%\WinCommander\bin\` (the phase-8 install destination)
/// and falls back to the dev sibling location (`target/debug/...`)
/// when not installed yet. Path-resolution logic lives in pro_install
/// so /ref docs and the get_pro_install_status command see the same
/// truth.
fn resolve_pro_binary() -> Result<PathBuf, String> {
    crate::pro_install::pro_resolve_path().ok_or_else(|| {
        "wincommander-pro.exe not found at %ProgramData%\\WinCommander\\bin\\ or next to current exe"
            .to_string()
    })
}

/// Spawn Pro, perform the handshake, and return the result. Pipe is
/// closed and child is killed before returning — this is the smoke-
/// test entrypoint for phase 7b verification, not the long-lived
/// session that phase 7c will introduce.
pub async fn handshake_pro_once() -> HandshakeResult {
    let _operation = match crate::pro_install::pro_operation_lease() {
        Ok(lease) => lease,
        Err(error) => {
            return HandshakeResult {
                ok: false,
                pipe: None,
                pro_version: None,
                binary_hash: None,
                error: Some(error),
            }
        }
    };
    crate::log_message_src(
        "info",
        "core",
        "[Sidecar] handshake_pro_once: resolving Pro binary",
    );
    let pro_path = match resolve_pro_binary() {
        Ok(p) => p,
        Err(e) => {
            crate::log_message_src(
                "error",
                "core",
                &format!("[Sidecar] handshake_pro_once: binary not found: {}", e),
            );
            return HandshakeResult {
                ok: false,
                pipe: None,
                pro_version: None,
                binary_hash: None,
                error: Some(e),
            };
        }
    };

    let (pipe_name, token) = match random_pipe_name().and_then(|pipe| Ok((pipe, random_session_token()?))) {
        Ok(values) => values,
        Err(error) => return HandshakeResult { ok: false, pipe: None, pro_version: None, binary_hash: None, error: Some(error) },
    };

    // Create the server side of the pipe BEFORE spawning Pro so Pro's
    // ClientOptions::open() finds it on the first try. ServerOptions
    // creates the pipe; first_pipe_instance(true) prevents another
    // process from squatting on the same name.
    let server: NamedPipeServer = match ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe_name)
    {
        Ok(s) => s,
        Err(e) => {
            return HandshakeResult {
                ok: false,
                pipe: Some(pipe_name),
                pro_version: None,
                binary_hash: None,
                error: Some(format!("pipe create failed: {}", e)),
            };
        }
    };

    // Spawn Pro.
    let mut cmd = Command::new(&pro_path);
    cmd.arg(format!("--core-pipe={}", pipe_name));
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return HandshakeResult {
                ok: false,
                pipe: Some(pipe_name),
                pro_version: None,
                binary_hash: None,
                error: Some(format!("spawn failed: {}", e)),
            };
        }
    };

    // Drain Pro's streams so a handshake-time error/panic is captured and the
    // piped buffers don't block Pro. Detached: they EOF when the child is
    // killed at the end of this smoke test.
    let _ = spawn_log_drain(child.stderr.take());
    let _ = spawn_log_drain(child.stdout.take());

    // Wait for the client to connect, then run the handshake.
    let result: Result<(String, String), String> = (async {
        timeout(HANDSHAKE_TIMEOUT, server.connect())
            .await
            .map_err(|_| "pipe connect timeout".to_string())?
            .map_err(|e| format!("pipe connect error: {}", e))?;

        let mut server = server;

        let verified =
            crate::sidecar_process_auth::verify_connected_pro(&server, child.id(), &pro_path)?;
        verify_pro_binary_hash(&verified.image_hash)?;

        // Step 1: send Hello to Pro.
        let outbound = Envelope::Hello(hello_from_free(&token));
        timeout(HANDSHAKE_TIMEOUT, write_envelope(&mut server, &outbound))
            .await
            .map_err(|_| "Hello write timeout".to_string())?
            .map_err(|e| format!("Hello write failed: {}", e))?;

        // Step 2: receive Pro's Hello ack.
        let inbound = timeout(HANDSHAKE_TIMEOUT, read_envelope(&mut server))
            .await
            .map_err(|_| "Hello read timeout".to_string())?
            .map_err(|e| format!("Hello read failed: {}", e))?;

        let Envelope::Hello(h) = inbound else {
            return Err("expected Hello ack from Pro, got different envelope".to_string());
        };

        if h.protocol_version != PROTOCOL_VERSION {
            return Err(format!(
                "protocol mismatch: free={}, pro={}",
                PROTOCOL_VERSION, h.protocol_version
            ));
        }

        if h.session_token != token {
            return Err("session token mismatch in Pro's ack".to_string());
        }

        // F-3: refuse handshake if Pro's reported SHA-256 isn't pinned.
        let reported_hash = h.binary_hash.clone().unwrap_or_default();
        if !reported_hash.eq_ignore_ascii_case(&verified.image_hash) {
            return Err(
                "Pro's reported hash does not match its independently verified image".to_string(),
            );
        }
        verify_pro_binary_hash(&reported_hash)?;

        Ok((h.pro_version.unwrap_or_default(), reported_hash))
    })
    .await;

    // Clean up — kill the child unconditionally; Bye-loop is phase 7c.
    let _ = child.start_kill();
    let _ = child.wait().await;

    match result {
        Ok((ver, hash)) => {
            crate::log_message_src(
                "info",
                "core",
                &format!(
                    "[Sidecar] handshake_pro_once: ok version={} hash={}",
                    ver,
                    if hash.len() >= 8 { &hash[..8] } else { &hash }
                ),
            );
            HandshakeResult {
                ok: true,
                pipe: Some(pipe_name),
                pro_version: Some(ver),
                binary_hash: Some(hash),
                error: None,
            }
        }
        Err(e) => {
            crate::log_message_src(
                "error",
                "core",
                &format!("[Sidecar] handshake_pro_once: failed: {}", e),
            );
            HandshakeResult {
                ok: false,
                pipe: Some(pipe_name),
                pro_version: None,
                binary_hash: None,
                error: Some(e),
            }
        }
    }
}

#[tauri::command]
pub async fn test_pro_handshake() -> Result<serde_json::Value, String> {
    let r = handshake_pro_once().await;
    serde_json::to_value(r).map_err(|e| e.to_string())
}

// ═══════════════════════════════════════════════════════════════════════
// Phase 7c — Long-lived session + paid-command dispatch
// ═══════════════════════════════════════════════════════════════════════

/// Spawn Pro and run the handshake, returning a kept-alive session
/// with a per-session reader task already running. The reader takes
/// ownership of the pipe's read half; dispatch only writes through
/// the write half.
/// Whether a spawned Pro child is a general pool worker or THE dedicated fleet
/// agent. Only the agent gets the FLEET_* env, so only the agent process runs
/// the enroll/heartbeat loop (spawn_if_configured keys off FLEET_URL) — pool
/// workers never race for the fleet-agent singleton. This is what lets us pin
/// the collectors + posture to the same process that drains + sends them
/// (Option G), fixing the per-process telemetry stranding without shrinking the
/// pool the lockdown cascade relies on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SessionRole {
    Worker,
    FleetAgent,
}

/// Incremented each time a Fleet-agent Pro process is started. Pro keeps its
/// "ever reported" Shield state in memory only, so a changed epoch tells the
/// Shield supervisor that status it already sent must be sent again.
static FLEET_AGENT_SESSION_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn fleet_agent_session_epoch() -> u64 {
    FLEET_AGENT_SESSION_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

async fn spawn_pro_session() -> Result<ProSession, String> {
    spawn_pro_session_with_role(SessionRole::Worker).await
}

async fn spawn_pro_session_with_role(role: SessionRole) -> Result<ProSession, String> {
    let operation = async move {
        let mut session = deadlines::while_open(
            shutdown_signal().subscribe(),
            spawn_pro_session_with_role_open(role),
        )
        .await
        .unwrap_or_else(|| Err("Pro session is closing".to_string()))?;
        if role == SessionRole::FleetAgent {
            // The Hello acknowledgement precedes Pro's optional Fleet startup.
            // A normal request cannot be serviced until startup has run, so keep
            // the lifecycle lease until that admission attempt is complete.
            let request = Request {
                request_id: next_request_id(),
                feature_id: "fleet_agent_status".to_string(),
                diagnostic_operation_id: None,
                args: serde_json::Value::Null,
            };
            dispatch_request(&mut session, request).await
                .map_err(|error| format!("Fleet agent startup could not be confirmed: {error}"))?;
        }
        Ok(session)
    };
    if role == SessionRole::FleetAgent {
        crate::fleet_agent::lifecycle_lease::launch(operation).await
    } else {
        operation.await
    }
}

async fn spawn_pro_session_with_role_open(role: SessionRole) -> Result<ProSession, String> {
    // Once a sidecar launch has completed successfully, preserve the pool's
    // parallel-start behavior for cascade work. The serialized path below is
    // needed only until the first confirmed launch or after a failure.
    if PRO_SPAWN_IS_HEALTHY.load(Ordering::Acquire) {
        let result = spawn_pro_session_unlocked(role).await;
        if result
            .as_ref()
            .err()
            .is_some_and(|error| !error.starts_with("PRO_UPDATE_IN_PROGRESS:"))
        {
            PRO_SPAWN_IS_HEALTHY.store(false, Ordering::Release);
            record_pro_spawn_failure();
        }
        return result;
    }

    // Keep the permit through the handshake. `Command::spawn` succeeds even
    // when Windows' native loader immediately rejects the child, so this is
    // the only point where concurrent callers can be coalesced before the OS
    // presents duplicate loader dialogs.
    let _spawn_guard =
        deadlines::admit(pro_spawn_gate().lock(), ADMISSION_TIMEOUT, "launch").await?;
    if let Some(error) = current_pro_spawn_cooldown_error() {
        return Err(error);
    }

    let result = spawn_pro_session_unlocked(role).await;
    if result.is_ok() {
        PRO_SPAWN_IS_HEALTHY.store(true, Ordering::Release);
        clear_pro_spawn_cooldown();
    } else if result
        .as_ref()
        .err()
        .is_some_and(|error| !error.starts_with("PRO_UPDATE_IN_PROGRESS:"))
    {
        PRO_SPAWN_IS_HEALTHY.store(false, Ordering::Release);
        record_pro_spawn_failure();
    }
    result
}

async fn spawn_pro_session_unlocked(role: SessionRole) -> Result<ProSession, String> {
    let _operation = crate::pro_install::pro_operation_lease()?;
    crate::log_message_src("info", "core", "[Sidecar] spawn_pro_session: start");
    let pro_path = resolve_pro_binary()?;
    let pipe_name = random_pipe_name()?;
    let token = random_session_token()?;

    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .create(&pipe_name)
        .map_err(|e| format!("pipe create: {}", e))?;

    let mut cmd = Command::new(&pro_path);
    cmd.arg(format!("--core-pipe={}", pipe_name));
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.kill_on_drop(true);
    // Pro can launch the local Privacy Shield on Free's behalf. Preserve
    // Free's PID through that child tree so only the session owned by this
    // Free process opts into the detector's fail-closed lifecycle.
    cmd.env("WINCMD_SHIELD_OWNER_PID", std::process::id().to_string());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    // Seed fleet agent env vars from persisted settings so spawn_if_configured()
    // in fleet_push.rs picks them up without requiring a runtime IPC round-trip.
    // ONLY the dedicated FleetAgent session gets these — pool workers stay
    // fleet-blind so exactly one process (this agent) owns the heartbeat AND the
    // collectors, keeping their in-process sample/signal queues co-located with
    // the loop that drains them.
    if role == SessionRole::FleetAgent {
        // Other Windows sessions may have changed the machine enrollment.
        // Launch is under the machine lifecycle lease; read fresh settings.
        crate::settings::invalidate_cache();
        if let Ok(s) = crate::settings::read_settings() {
            let fleet = &s.app.fleet;
            if fleet.enabled && !fleet.server_url.is_empty() {
                cmd.env("FLEET_URL", &fleet.server_url);
                cmd.env("FLEET_AGENT_ROLE", "1");
                // Stable device id so the env/reboot enroll path reuses the SAME fleet
                // row instead of registering a new device each launch (no duplicates).
                if !s.device_id.is_empty() {
                    cmd.env("FLEET_DEVICE_ID", &s.device_id);
                }
                if fleet.dispatch {
                    cmd.env("FLEET_DISPATCH", "1");
                }
                if !fleet.signing_key_pub.is_empty() {
                    cmd.env("FLEET_SIGNING_KEY_PUB", &fleet.signing_key_pub);
                }
            }
        }
    }

    let mut child = cmd.spawn().map_err(|e| format!("spawn: {}", e))?;

    // Drain Pro's stdout/stderr into the unified log (source `pro`) so its
    // errors/panics are visible in the in-app Error Center — and so the piped
    // streams are actually read (an unread pipe eventually blocks Pro).
    let mut log_drains: Vec<JoinHandle<()>> = Vec::new();
    log_drains.extend(spawn_log_drain(child.stderr.take()));
    log_drains.extend(spawn_log_drain(child.stdout.take()));

    // Handshake runs on the unsplit pipe so both read and write side
    // of read_envelope/write_envelope see a single &mut. Only after
    // the Hello ack succeeds do we io::split() and hand the read half
    // to the reader task.
    timeout(HANDSHAKE_TIMEOUT, server.connect())
        .await
        .map_err(|_| "pipe connect timeout".to_string())?
        .map_err(|e| format!("pipe connect error: {}", e))?;

    let verified =
        crate::sidecar_process_auth::verify_connected_pro(&server, child.id(), &pro_path)?;
    verify_pro_binary_hash(&verified.image_hash)?;

    let outbound = Envelope::Hello(hello_from_free(&token));
    timeout(HANDSHAKE_TIMEOUT, write_envelope(&mut server, &outbound))
        .await
        .map_err(|_| "Hello write timeout".to_string())?
        .map_err(|e| format!("Hello write: {}", e))?;

    let inbound = timeout(HANDSHAKE_TIMEOUT, read_envelope(&mut server))
        .await
        .map_err(|_| "Hello read timeout".to_string())?
        .map_err(|e| format!("Hello read: {}", e))?;

    let vault_runtime_version = match inbound {
        Envelope::Hello(h)
            if h.session_token == token && h.protocol_version == PROTOCOL_VERSION =>
        {
            // F-3: refuse the live session if Pro's reported SHA-256
            // isn't in the pinned-hash set. Same gate as the smoke-test
            // handshake (handshake_pro_once) — defence-in-depth against
            // a locally-swapped wincommander-pro.exe.
            let reported_hash = h.binary_hash.clone().unwrap_or_default();
            if !reported_hash.eq_ignore_ascii_case(&verified.image_hash) {
                return Err(
                    "Pro's reported hash does not match its independently verified image"
                        .to_string(),
                );
            }
            let pro_ver = h.pro_version.as_deref().unwrap_or("unknown");
            crate::log_message_src(
                "info",
                "core",
                &format!(
                    "[Sidecar] spawn_pro_session: Hello ack received version={} hash={}",
                    pro_ver,
                    if reported_hash.len() >= 8 {
                        &reported_hash[..8]
                    } else {
                        &reported_hash
                    }
                ),
            );
            verify_pro_binary_hash(&reported_hash).map_err(|e| {
                crate::log_message_src(
                    "error",
                    "core",
                    &format!("[Sidecar] spawn_pro_session: hash verify failed: {}", e),
                );
                e
            })?;
            crate::log_message_src(
                "info",
                "core",
                "[Sidecar] spawn_pro_session: handshake verified, session live",
            );
            if role == SessionRole::FleetAgent {
                FLEET_AGENT_SESSION_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            h.vault_runtime_version
        }
        Envelope::Hello(_) => {
            crate::log_message_src(
                "error",
                "core",
                "[Sidecar] spawn_pro_session: session/protocol mismatch in Pro Hello ack",
            );
            return Err("session/protocol mismatch in Pro Hello ack".to_string());
        }
        _ => {
            crate::log_message_src(
                "error",
                "core",
                "[Sidecar] spawn_pro_session: expected Hello as first frame from Pro",
            );
            return Err("expected Hello as first frame from Pro".to_string());
        }
    };

    // Handshake ok — split the pipe and spawn the reader. tokio::io::split
    // works for any AsyncRead+AsyncWrite; named-pipe halves serialise at
    // the per-poll level but yield while parked, so a parked read does
    // not block writes.
    let (read_half, write_half) = tokio::io::split(server);
    let write_half = Arc::new(Mutex::new(write_half));
    let inflight: InflightMap = Arc::new(Mutex::new(HashMap::new()));
    // Production notification sink: re-emit via the global AppHandle.
    // If APP_HANDLE hasn't been set yet (would only happen if a paid
    // dispatch fires before setup() ran — currently impossible because
    // set_app_handle is the first thing in setup), the notification is
    // dropped with a warning.
    //
    // Special event: "wc-native-toast" — Pro has no Tauri context, so it sends
    // this event when a paid watcher wants to show an out-of-app alert. Payload
    // shape: { "title": "...", "body": "..." }. Free's reader opens the custom
    // alert window on Pro's behalf. Other notification events flow to the
    // frontend via app.emit() unchanged.
    let (scrub_tick, scrub_progress) = tokio::sync::watch::channel(());
    let on_notification: NotificationSink = Box::new(move |event, payload| {
        // A finished Fleet command wakes the apply loop here, whether or not a
        // window exists; the generic emit below then reaches any open window.
        crate::fleet_state_wake::on_pro_notification(&event);
        // Safe Copy runs headlessly, so its scrub progress must reach the
        // path-free observer even when this process has no Tauri AppHandle.
        // Only forward numeric counters here; the Pro payload's `file` field
        // and any other path-bearing data are intentionally not passed on.
        if event == "scrub-progress" {
            scrub_tick.send_replace(());
            let current = payload
                .get("current")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| usize::try_from(value).ok());
            let total = payload
                .get("total")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| usize::try_from(value).ok());
            if let (Some(current), Some(total)) = (current, total) {
                if total > 0 {
                    crate::safe_clip::report_safe_copy_scrub_progress(current, total);
                }
            }
        }

        let Some(app) = APP_HANDLE.get() else {
            if event == "scrub-progress" {
                return;
            }
            crate::log_message(
                "warn",
                &format!(
                    "[ProReader] no AppHandle yet, dropping notification '{}'",
                    event
                ),
            );
            return;
        };
        if event == "wc-native-toast" {
            let title = payload
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("WinCommander");
            let body = payload.get("body").and_then(|v| v.as_str()).unwrap_or("");
            if let Err(e) = crate::native_notify::show_native_notification(app, title, body) {
                crate::log_message(
                    "warn",
                    &format!("[ProReader] wc-native-toast custom alert failed: {}", e),
                );
            }
            return;
        }
        // Evidence bridge: Pro collectors send structured evidence events over
        // the notification channel so they can record to the Free ledger without
        // a direct crate dependency.  Payload shape: { source, severity, summary,
        // detail? }.  Best-effort — a ledger write failure never drops the event
        // from the frontend (we still emit it below so the UI can react).
        if event == "argus-evidence" {
            let source = payload
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("argus")
                .to_string();
            let severity = payload
                .get("severity")
                .and_then(|v| v.as_str())
                .unwrap_or("info")
                .to_string();
            let summary = payload
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            // Detail may arrive as a plain string or as a structured JSON value.
            // Single-encode either way so the ledger never stores a double-encoded
            // stringified-JSON literal: pass strings through as-is, serialise any
            // other non-null value once, treat null/absent as None.
            let detail = match payload.get("detail") {
                Some(serde_json::Value::String(s)) => Some(s.clone()),
                Some(serde_json::Value::Null) | None => None,
                Some(v) => serde_json::to_string(v).ok(),
            };
            if crate::evidence::evidence_record(source, severity, summary, detail).is_err()
                && app.emit("evidence-record-failed", ()).is_err()
            {
                crate::log_message("warn", "Evidence recording failed; alert delivery unavailable");
            }
            // The evidence payload remains internal; only failures are signalled.
            return;
        }

        if let Err(e) = app.emit(&event, payload) {
            crate::log_message(
                "warn",
                &format!("[ProReader] app.emit('{}') failed: {}", event, e),
            );
        }
    });
    let reader = tokio::spawn(reader_loop(
        read_half,
        inflight.clone(),
        Zeroizing::new(token.clone()),
        on_notification,
        Some(write_half.clone()),
        role == SessionRole::FleetAgent,
    ));

    Ok(ProSession {
        vault_runtime_version,
        write: write_half,
        child,
        session_token: token,
        inflight,
        scrub_progress,
        reader: Some(reader),
        log_drains,
    })
}

/// Send one Request over the live session and await its matching Response
/// via the reader task. Returns Err on transport failure (caller drops
/// the session and retries on the next call) or Pro-side ErrorReply
/// (semantic error — propagate).
///
/// Demuxed reads:
///   - The per-session `reader_loop` owns the read half of the pipe.
///   - Dispatcher inserts a oneshot sender keyed by `request_id` into
///     `session.inflight`, writes the (signed) Request, then awaits
///     the receiver.
///   - Reader looks up the request_id and signals via the oneshot.
///
/// Phase 9b — wire-level integrity:
///   - Outbound Request is signed with the session token via
///     `Envelope::sign(token)` before write_envelope.
///   - Inbound reply is verified by the reader; tampered or replayed
///     frames are dropped and never reach the dispatcher.
///   - Hello / Bye remain unsigned (Hello establishes the key; Bye
///     happens during teardown).
async fn dispatch_request(
    session: &mut ProSession,
    req: Request,
) -> Result<serde_json::Value, DispatchFailure> {
    deadlines::while_open(
        shutdown_signal().subscribe(),
        dispatch_request_open(session, req),
    )
    .await
    .unwrap_or_else(|| {
        Err(DispatchFailure::OutcomeUnknown(
            "Pro session is closing".to_string(),
        ))
    })
}

async fn dispatch_request_open(
    session: &mut ProSession,
    req: Request,
) -> Result<serde_json::Value, DispatchFailure> {
    let request_id = req.request_id;
    let request_timeout = request_timeout_for(&req.feature_id, &req.args);
    let is_scrub = scrub::matches(&req.feature_id);
    let (tx, rx) = oneshot::channel();

    // Insert before write so a fast reader (already-buffered reply)
    // doesn't miss the dispatcher. Removed on any return path.
    session.inflight.lock().await.insert(request_id, tx);

    let signed = Envelope::Request(req).sign(&session.session_token);
    let write_result = deadlines::write_frame(&session.write, &signed, WRITE_TIMEOUT).await;
    // SignedEnvelope clears its serialized body on drop. Do not retain a
    // password or selected path while waiting for a long-running reply.
    drop(signed);
    if let Err(e) = write_result {
        // Take our sender back out — reader would otherwise hold a
        // dangling entry forever for this id (no reply will arrive).
        session.inflight.lock().await.remove(&request_id);
        return Err(e);
    }

    let waited = match request_timeout {
        Some(idle) if is_scrub => {
            deadlines::while_progressing(rx, session.scrub_progress.clone(), idle).await
        }
        Some(request_timeout) => timeout(request_timeout, rx).await.ok(),
        None => Some(rx.await),
    };
    let Some(response) = waited else {
        session.inflight.lock().await.remove(&request_id);
        return Err(DispatchFailure::OutcomeUnknown(
            "Pro response timeout".to_string(),
        ));
    };
    match response {
        Ok(result) => result.map_err(|error| {
            if error.starts_with("[pro:") {
                DispatchFailure::Rejected(error)
            } else {
                DispatchFailure::OutcomeUnknown(error)
            }
        }),
        Err(_recv_err) => {
            // Sender dropped — either reader exited (pipe closed, EOF,
            // protocol break) or someone else cleared the map. Either
            // way the session is no longer healthy and the caller's
            // transport-error retry path will spawn a fresh one.
            // Check the child before returning the transport error. This turns
            // an otherwise opaque "reader exited" report into a useful
            // diagnosis when Pro really did terminate, while still accurately
            // reporting a pipe-only failure when the child remains alive.
            let child_state = match session.child.try_wait() {
                Ok(Some(status)) => format!("Pro exited with status {status}"),
                Ok(None) => "Pro is still running but its IPC pipe closed".to_string(),
                Err(error) => format!("could not inspect Pro exit status: {error}"),
            };
            Err(DispatchFailure::OutcomeUnknown(format!(
                "Pro reader exited before responding ({child_state})"
            )))
        }
    }
}

/// Public entrypoint — used by run_backend_script when the command is paid
/// AND Pro is installed AND the user has a paid entitlement. Multiple
/// concurrent calls can run truly in parallel, each on a different
/// session out of the pool, up to POOL_CAPACITY. On any transport
/// error the broken session is dropped (not returned to the pool); the
/// next dispatch transparently spawns a fresh one.
/// Feature ids that MUST run in the dedicated fleet-agent process — everything
/// touching that process's in-memory state: the enroll/heartbeat/posture/
/// unenroll channel (`fleet_agent_*`), every Argus collector, and every
/// stateful monitor lifecycle/history/config surface. Routing these to the one
/// agent session co-locates collection, status, and transmission. Fail-safe by
/// construction: an agent-affine id that slips to the pool only reproduces the
/// pre-fix stranding (no regression), and a non-agent id sent to the agent just
/// serialises one extra light command — neither breaks anything.
fn is_agent_affine(feature_id: &str) -> bool {
    feature_id.starts_with("fleet_agent_")
        // The closed autonomous lab bridge creates and clears the durable
        // Fleet-agent session.  Sending either half through an ordinary pool
        // worker can leave the CLI waiting behind unrelated GUI work and can
        // split lifecycle state across Pro processes.
        || matches!(feature_id, "fleet_lab_join" | "fleet_lab_cleanup")
        || feature_id.contains("argus")
        || feature_id.starts_with("start_session_monitor")
        || feature_id.starts_with("stop_session_monitor")
        || feature_id == "session_monitor_status"
        // Decoy monitoring has a watcher, audit listener, recent-event ring,
        // and Fleet queue that must remain in one durable Pro process. Keep
        // this closed list: a name containing "decoy" is not an entitlement
        // or process-affinity contract by itself.
        || matches!(feature_id,
            "start_decoy_monitor"
                | "stop_decoy_monitor"
                | "decoy_monitor_status"
                | "enroll_decoy"
                | "remove_decoy"
                | "list_decoys"
                | "drop_standard_decoys"
                | "delete_decoy"
                | "get_decoy_recent"
                | "clear_decoy_recent"
                | "set_decoy_read_audit_enabled"
                | "decoy_read_audit_status"
                | "get_last_access_tracking_status"
                | "enable_last_access_tracking"
        )
        // "Access & Session Monitor" (Windows Security-log anomaly detector):
        // its collector state + the "access" Argus signals it enqueues live in
        // the ONE fleet-agent process, so its start/stop/status/recent/clear
        // MUST route there too. Missing this let a local toggle land on any
        // pooled worker and strand its state/signals from the fleet-agent that
        // drains them — the exact multi-process gap the dedicated agent session
        // was created to close (it just wasn't listed here).
        || feature_id.contains("auth_anomaly")
        // All other stateful monitor surfaces use the same durable Pro
        // process as their start/stop/status/history/config calls. Without
        // this closed list, a status request can land on a different pooled
        // worker and look as if a running monitor is off (or lose its
        // in-memory alert ring). Read-only scans that do not own monitor
        // state remain on the normal pool.
        || matches!(feature_id,
            "monitoring_overview"
                | "start_network_honeypot"
                | "reconcile_network_honeypot"
                | "stop_network_honeypot"
                | "network_honeypot_status"
                | "get_network_honeypot_recent"
                | "clear_network_honeypot_recent"
                | "get_network_honeypot_bind_all_interfaces"
                | "set_network_honeypot_bind_all_interfaces"
                | "get_network_honeypot_ports"
                | "set_network_honeypot_port_enabled"
                | "add_network_honeypot_custom_port"
                | "remove_network_honeypot_custom_port"
                | "start_wifi_guard"
                | "stop_wifi_guard"
                | "wifi_guard_status"
                | "get_wifi_guard_recent"
                | "clear_wifi_guard_recent"
                | "get_wifi_guard_known"
                | "get_wifi_guard_baseline"
                | "configure_wifi_guard"
                | "clear_wifi_guard_known"
                | "add_wifi_guard_ssid"
                | "trust_wifi_guard_current"
                | "start_usb_monitor"
                | "reconcile_usb_guard"
                | "stop_usb_monitor"
                | "usb_monitor_status"
                | "get_usb_timeline"
                | "clear_usb_timeline"
                | "set_usb_monitor_notify"
                | "start_usb_metering"
                | "stop_usb_metering"
                | "usb_metering_status"
                | "get_usb_transfer_stats"
                | "clear_usb_transfer_stats"
                | "set_usb_metering_config"
                | "start_usb_hid_guard"
                | "stop_usb_hid_guard"
                | "usb_hid_guard_status"
                | "set_usb_hid_guard_sensitivity"
                | "get_usb_hid_alerts"
                | "clear_usb_hid_alerts"
                | "usb_hid_guard_allow_device"
                | "usb_hid_guard_disallow_device"
                | "usb_hid_guard_allow_list"
                | "start_usb_hid_approval_gate"
                | "stop_usb_hid_approval_gate"
                | "usb_hid_approval_gate_status"
                | "get_usb_hid_pending_approvals"
                | "begin_usb_hid_visual_challenge"
                | "submit_usb_hid_visual_challenge_digit"
                | "approve_usb_hid_once"
                | "trust_usb_hid_always"
                | "block_usb_hid_pending"
                | "usb_device_trust_score"
                | "start_usb_autosandbox"
                | "stop_usb_autosandbox"
                | "usb_autosandbox_status"
                | "set_usb_autosandbox_config"
                | "get_usb_autosandbox_recent"
                | "clear_usb_autosandbox_recent"
                | "Set-UsbDeviceBlock"
                | "Set-UsbDeviceAllow"
                | "Set-UsbVolumeReadOnly"
                | "Invoke-UsbQuarantine"
                | "start_ransomware_etw"
                | "stop_ransomware_etw"
                | "ransomware_etw_status"
                | "attribute_ransomware"
                | "set_ransomware_etw_config"
                | "start_remote_access_monitor"
                | "stop_remote_access_monitor"
                | "remote_access_monitor_status"
                | "get_remote_access_recent"
                | "clear_remote_access_recent"
                | "get_remote_access_tools"
                | "set_remote_access_tool_enabled"
                | "start_screen_capture_watch"
                | "stop_screen_capture_watch"
                | "screen_capture_watch_status"
                | "get_recent_screen_capture"
                | "clear_recent_screen_capture"
                | "Get-DriverHealth"
                | "start_driver_watch"
                | "stop_driver_watch"
                | "driver_watch_status"
                | "start_remote_support"
                | "stop_remote_support"
                | "remote_support_status"
                | "Get-VulnerableDrivers"
                | "generate_canary"
                | "list_canaries"
                | "delete_canary"
                | "start_canary_listener"
                | "stop_canary_listener"
                | "canary_listener_status"
                | "get_canary_recent"
                | "clear_canary_recent"
                | "get_print_audit_status"
                | "set_print_audit_enabled"
                | "get_print_audit_log"
                | "start_ink_receipt"
                | "stop_ink_receipt"
                | "ink_receipt_status"
                | "get_ink_receipt_recent"
                | "start_clipboard_guard"
                | "stop_clipboard_guard"
                | "clipboard_guard_status"
                | "get_clipboard_guard_recent"
                | "report_clipboard_event"
        )
}

/// The single, long-lived fleet-agent Pro session, held OUT of the general pool
/// so agent-affine dispatches always reach the same process and so it is never
/// dropped (dropping the ProSession kills the child via kill_on_drop, which
/// would stop the heartbeat).
fn agent_session_slot() -> &'static tokio::sync::Mutex<Option<ProSession>> {
    static AGENT: OnceLock<tokio::sync::Mutex<Option<ProSession>>> = OnceLock::new();
    AGENT.get_or_init(|| tokio::sync::Mutex::new(None))
}

/// Run an agent-affine command on the dedicated fleet-agent session. Returns
/// `Some(result)` when it ran there; `None` when the agent session couldn't be
/// established. The caller must surface that failure rather than query a pool
/// worker, because pool state is not authoritative for an agent-affine monitor.
/// Does NOT take a pool-semaphore permit — the agent session is outside the pool,
/// so this never steals cascade width.
async fn try_dispatch_via_agent(
    feature_id: &str,
    args: &serde_json::Value,
) -> Option<Result<serde_json::Value, String>> {
    let mut slot =
        match deadlines::admit(agent_session_slot().lock(), ADMISSION_TIMEOUT, "agent").await {
            Ok(slot) => slot,
            Err(error) => return Some(Err(error)),
        };
    if *shutdown_signal().borrow() {
        return Some(Err("Pro session is closing".to_string()));
    }
    let mut session = match slot.take() {
        Some(s) => s,
        None => match spawn_pro_session_with_role(SessionRole::FleetAgent).await {
            Ok(s) => s,
            Err(e) => {
                crate::log_message(
                    "warn",
                    &format!("[Sidecar] agent session unavailable ({e}); falling back to pool"),
                );
                return None;
            }
        },
    };
    // Same transport-retry contract as the pool path, kept separate so the
    // working pool path is untouched.
    for attempt in 0..2 {
        let req = Request {
            request_id: next_request_id(),
            feature_id: feature_id.to_string(),
            diagnostic_operation_id: None,
            args: args.clone(),
        };
        match dispatch_request(&mut session, req).await {
            Ok(v) => {
                *slot = Some(session); // keep the agent process alive for the heartbeat
                return Some(Ok(v));
            }
            Err(DispatchFailure::Rejected(e)) => {
                *slot = Some(session);
                return Some(Err(e));
            }
            Err(transport_err) => {
                // A one-time lab enrollment capability must not be replayed
                // after any ambiguous transport failure or timeout.
                if attempt == 0 && feature_id != "fleet_lab_join" && transport_err.may_retry() {
                    crate::log_message(
                        "warn",
                        &format!(
                            "[ProAgent] transport error, respawning agent session: {transport_err}"
                        ),
                    );
                    session = match spawn_pro_session_with_role(SessionRole::FleetAgent).await {
                        Ok(s) => s,
                        Err(e) => {
                            return Some(Err(format!(
                                "agent respawn failed: {e} (initial: {transport_err})"
                            )));
                        }
                    };
                    continue;
                }
                let prefix = if feature_id == "fleet_lab_join" {
                    "Fleet lab join failed without retry"
                } else if !transport_err.may_retry() {
                    "Pro operation outcome unknown; request was not replayed"
                } else {
                    "agent transport error"
                };
                return Some(Err(format!("{prefix}: {transport_err}")));
            }
        }
    }
    None
}

#[path = "sidecar_backup.rs"]
mod backup;

async fn dispatch_backup_command(
    feature_id: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    backup::run(async {
        // This child never enters the ordinary pool or the persistent agent session.
        // The separate permit already bounds launch attempts. A stalled backup
        // handshake must not hold protection's spawn gate or change its cooldown.
        let mut session = deadlines::while_open(
            shutdown_signal().subscribe(),
            spawn_pro_session_unlocked(SessionRole::Worker),
        )
        .await
        .unwrap_or_else(|| Err("Pro session is closing".into()))
        .map_err(|error| format!("backup_not_started: {error}"))?;
        let request = Request {
            request_id: next_request_id(),
            feature_id: feature_id.to_owned(),
            diagnostic_operation_id: None,
            args,
        };
        match dispatch_request(&mut session, request).await {
            Ok(value) => Ok(value),
            Err(DispatchFailure::Rejected(error)) => Err(format!("backup_rejected: {error}")),
            Err(_) => Err(
                "backup_outcome_unknown; request was not replayed; check retained files before use"
                    .into(),
            ),
        }
        // Dropping the owned session aborts its readers and kills its child, including on cancellation.
    })
    .await
}

#[path = "sidecar_scrub.rs"]
mod scrub;

async fn dispatch_scrub_command(
    feature_id: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let _permit = scrub::admit(SCRUB_ADMISSION_TIMEOUT).await?;
    if *shutdown_signal().borrow() {
        return Err("Pro session is closing".to_string());
    }
    let mut session = match take_pooled_pro_session().await {
        Some(session) => session,
        None => spawn_pro_session()
            .await
            .map_err(|error| format!("Pro spawn failed: {error}"))?,
    };
    let request = Request {
        request_id: next_request_id(),
        feature_id: feature_id.to_owned(),
        diagnostic_operation_id: None,
        args,
    };
    match dispatch_request(&mut session, request).await {
        Ok(value) => {
            return_pro_session_to_pool(session).await;
            Ok(value)
        }
        Err(DispatchFailure::Rejected(error)) => {
            return_pro_session_to_pool(session).await;
            Err(error)
        }
        Err(transport_err) => {
            // A scrub can rewrite its input or output before Pro sends its
            // response. Replaying it after a broken/slow IPC response can
            // run a second scrub concurrently against those same files.
            // Drop this session (which kills its child) and let the caller
            // decide whether to retry after the original operation stops.
            crate::log_message(
                "error",
                &format!(
                    "[Sidecar] '{}' failed without retry to avoid replaying file mutations: {}",
                    feature_id, transport_err
                ),
            );
            Err(format!(
                "Metadata scrub could not finish safely and was not retried: {}",
                transport_err
            ))
        }
    }
}

pub async fn dispatch_paid_command(
    feature_id: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let _operation = crate::pro_install::pro_operation_lease()?;
    crate::log_message(
        "info",
        &format!(
            "[Sidecar] dispatch_paid_command entry: feature_id='{}'",
            feature_id
        ),
    );

    // ── Investigator-mode Pro refusal (narrowed 2026-05-21) ──────────────
    // Earlier this block refused EVERY paid command in investigator mode,
    // which over-applied — an investigator licence could not even READ
    // the Mesh VPN status, because Get-MeshVPNStatus / Start-MeshVPNLogin are paid-tier but
    // touch nothing related to evidence. The mesh-VPN panel then showed "infinite
    // loading" while the dispatch was rejected silently behind the
    // scenes.
    //
    // New rule mirrors the dispatch-layer prefix gate in backend.rs:
    // refuse only when the Pro command's verb is one of the irreversible
    // families. Read verbs (Get-*) and benign user-flow verbs
    // (Start-MeshVPNLogin, Open-ActivationSettings) pass through. Truly
    // irreversible Pro commands stay refused -- Invoke-MasterPrivacyClean,
    // Invoke-7Erase, Set-OEMInformation, Send-ContingencySignal,
    // Block-Protocol, Hide-BackendApps, Remove-AppxByName, etc.
    //
    // Investigator-mode safety is unchanged in practice: the genuine
    // "clear the seized device" surface is still refused; only the
    // non-irreversible paid features that an examiner might legitimately
    // need (e.g. mesh-VPN status to ferry evidence across the lab) get
    // through.
    if crate::license::is_advanced_mode() {
        let mutating = feature_id.starts_with("Clear-")
            || feature_id.starts_with("Erase-")
            || feature_id.starts_with("Remove-")
            || feature_id.starts_with("Reset-")
            || feature_id.starts_with("Invoke-")
            || feature_id.starts_with("Send-")
            || feature_id.starts_with("Block-")
            || feature_id.starts_with("Hide-")
            || feature_id.starts_with("Set-")
            || feature_id.starts_with("Register-")
            || feature_id.starts_with("Disable-")
            || feature_id.starts_with("Enable-")
            // P2: cascade dispatch — each step is irreversible; the
            // full_lockdown gate above already refuses, but belt-and-braces
            // here catches any direct sidecar calls.
            || feature_id == "run_destruct_step"
            || matches!(feature_id, "backup_container_export" | "backup_generation_restore");
        if mutating {
            let msg = format!(
                "Refused: investigator mode does not run state-mutating Pro commands. \
                 '{}' would taint evidence. Logged.",
                feature_id
            );
            crate::log_message("warn", &format!("[Investigator] {}", msg));
            return Err(msg);
        }
    }

    if !crate::pro_install::pro_is_installed() {
        crate::log_message(
            "warn",
            &format!(
                "[Sidecar] '{}' aborted: pro_is_installed()=false",
                feature_id
            ),
        );
        // Special string -- the frontend's executeBackendCommand toast
        // handler watches for this exact prefix and auto-opens the
        // InstallProDialog instead of just showing a toast. Keep it
        // stable; if it changes, update src/hooks/useBackend.ts too.
        return Err(
            "PRO_NOT_INSTALLED:WinCommander Pro is not installed. Click 'Install Pro' to download it."
                .to_string(),
        );
    }
    crate::log_message(
        "info",
        &format!(
            "[Sidecar] '{}' pro_is_installed=true, proceeding to dispatch",
            feature_id
        ),
    );

    if backup::matches(feature_id) {
        return dispatch_backup_command(feature_id, args).await;
    }
    if scrub::matches(feature_id) {
        return dispatch_scrub_command(feature_id, args).await;
    }

    // Agent-affine commands (fleet, collectors, and stateful monitors) run on
    // the dedicated fleet-agent session so their in-process state stays
    // co-located with the heartbeat loop that drains it. This path is outside
    // the pool (no semaphore permit -> does not shrink cascade width) and
    // returns an explicit error if the agent session cannot be established.
    if is_agent_affine(feature_id) {
        if let Some(result) = try_dispatch_via_agent(feature_id, &args).await {
            return result;
        }
        return Err(format!(
            "agent session unavailable for authoritative '{feature_id}' state"
        ));
    }

    // Cap concurrent dispatches at POOL_CAPACITY. The permit lives
    // until function exit; any extra dispatches wait FIFO at acquire().
    let _permit = deadlines::admit(pool_semaphore().acquire(), ADMISSION_TIMEOUT, "worker")
        .await?
        .map_err(|e| format!("pool semaphore closed: {}", e))?;
    if *shutdown_signal().borrow() {
        return Err("Pro session is closing".to_string());
    }

    // Try to reuse an idle session; spawn a fresh one if none free.
    // The pool lock is released BEFORE awaiting spawn — otherwise
    // a slow spawn would block other dispatches from claiming idle
    // sessions in parallel.
    let popped = take_pooled_pro_session().await;
    let mut session: ProSession = match popped {
        Some(s) => {
            crate::log_message(
                "info",
                &format!("[Sidecar] '{}' reused pooled session", feature_id),
            );
            s
        }
        None => {
            crate::log_message(
                "info",
                &format!("[Sidecar] '{}' spawning fresh pro session", feature_id),
            );
            match spawn_pro_session().await {
                Ok(s) => {
                    crate::log_message("debug", &format!("[Sidecar] '{}' spawn ok", feature_id));
                    s
                }
                Err(e) => {
                    crate::log_message(
                        "error",
                        &format!("[Sidecar] '{}' spawn failed: {}", feature_id, e),
                    );
                    return Err(format!("Pro spawn failed: {}", e));
                }
            }
        }
    };

    // Retry only before writing starts; a lost reply cannot prove no mutation occurred.
    for attempt in 0..2 {
        if let Err(error) =
            vault_contract::require_vault_runtime(feature_id, session.vault_runtime_version)
        {
            return_pro_session_to_pool(session).await;
            return Err(error);
        }
        // Build a fresh Request per attempt — ids are session-scoped,
        // so a respawn means we want a new one on the new session.
        let req = Request {
            request_id: next_request_id(),
            feature_id: feature_id.to_string(),
            diagnostic_operation_id: None,
            args: args.clone(),
        };

        match dispatch_request(&mut session, req).await {
            Ok(v) => {
                let preview =
                    serde_json::to_string(&v).unwrap_or_else(|_| "<unserializable>".to_string());
                let preview_short = if preview.len() > 600 {
                    // KT: slice on a char boundary — serde_json emits raw UTF-8,
                    // so Pro results with multi-byte chars (paths, SSIDs, emoji)
                    // straddling byte 600 would panic on a naive `&preview[..600]`.
                    let mut end = 600;
                    while end > 0 && !preview.is_char_boundary(end) {
                        end -= 1;
                    }
                    format!(
                        "{}... [truncated, total len={}]",
                        &preview[..end],
                        preview.len()
                    )
                } else {
                    preview
                };
                crate::log_message(
                    "info",
                    &format!(
                        "[Sidecar] '{}' dispatch ok (attempt {}) result={}",
                        feature_id,
                        attempt + 1,
                        preview_short
                    ),
                );
                // Healthy session → return it to the pool for reuse.
                return_pro_session_to_pool(session).await;
                return Ok(v);
            }
            Err(DispatchFailure::Rejected(e)) => {
                crate::log_message(
                    "warn",
                    &format!("[Sidecar] '{}' semantic error: {}", feature_id, e),
                );
                // Semantic error — pipe is still healthy, recycle.
                return_pro_session_to_pool(session).await;
                return Err(e);
            }
            Err(transport_err) if is_vault_mount_mutation(feature_id) => {
                crate::log_message("error", &format!(
                    "[Sidecar] '{feature_id}' result unknown; mutation was not replayed: {transport_err}"
                ));
                return Err(if transport_err.message() == "Pro response timeout" {
                    "vault_request_timeout"
                } else {
                    "vault_operation_unconfirmed"
                }
                .to_string());
            }
            Err(transport_err) if !transport_err.may_retry() => {
                return Err(format!(
                    "Pro operation outcome unknown; request was not replayed: {transport_err}"
                ));
            }
            Err(transport_err) => {
                // Transport-level failure — drop the broken session.
                if attempt == 0 {
                    crate::log_message(
                        "warn",
                        &format!(
                            "[ProPool] transport error on attempt 1, respawning: {}",
                            transport_err
                        ),
                    );
                    session = match spawn_pro_session().await {
                        Ok(s) => s,
                        Err(e) => {
                            return Err(format!(
                                "Pro spawn failed after transport error: {} (initial: {})",
                                e, transport_err
                            ));
                        }
                    };
                    continue;
                }
                // Second attempt also failed — surface the most recent
                // error (more relevant than the stale-pipe one).
                crate::log_message(
                    "error",
                    &format!(
                        "[Sidecar] '{}' transport failure both attempts: {}",
                        feature_id, transport_err
                    ),
                );
                return Err(format!("Pro transport error: {}", transport_err));
            }
        }
    }
    // Unreachable: the loop always returns by attempt 2.
    Err("Pro transport error: retry loop exited unexpectedly".to_string())
}

/// QA / dev surface: round-trip one Request through the live session.
/// Compiled out of release builds (C3) — an ungated pass-through to every Pro
/// command must never be reachable from the assumed-compromised WebView. Even
/// in debug it now requires a paid entitlement so it cannot bypass the tier gate.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn test_pro_dispatch(
    feature_id: String,
    args: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    crate::license::require_paid("test_pro_dispatch")?;
    if !test_dispatch_allows(&feature_id) {
        return Err("destructive commands are unavailable through test_pro_dispatch".to_string());
    }
    dispatch_paid_command(&feature_id, args.unwrap_or(serde_json::Value::Null)).await
}

#[cfg(any(debug_assertions, test))]
fn test_dispatch_allows(feature_id: &str) -> bool {
    matches!(feature_id, "get_decoy_recent")
}

/// Best-effort graceful shutdown for this desktop session. It drains both the
/// ordinary pool and the dedicated Fleet worker so quitting WinCommander does
/// not leave a user-owned Pro child behind.
pub async fn close_pro_session() {
    shutdown_signal().send_replace(true);
    drain_pro_sessions_bounded().await;
}

/// Replacement is temporary: the maintenance lease blocks new work across
/// sessions until either the update commits or the previous image is retained.
/// Never clear the permanent shutdown signal if the app is also quitting.
pub(crate) async fn drain_pro_sessions_for_update(
    _maintenance: &crate::pro_install::update_guard::Maintenance,
) {
    drain_pro_sessions_bounded().await;
}

async fn drain_pro_sessions_bounded() {
    if timeout(Duration::from_secs(10), close_pro_session_inner())
        .await
        .is_err()
    {
        crate::log_message("warn", "[Sidecar] shutdown deadline reached");
    }
}

async fn close_pro_session_inner() {
    let sessions = match timeout(SHUTDOWN_STAGE_TIMEOUT, pro_session_pool().lock()).await {
        Ok(mut pool) => std::mem::take(&mut *pool),
        Err(_) => {
            crate::log_message("warn", "[Sidecar] worker shutdown admission timed out");
            Vec::new()
        }
    };
    stop_pro_sessions(sessions.into_iter().map(|entry| entry.session).collect()).await;

    let agent = match timeout(SHUTDOWN_STAGE_TIMEOUT, agent_session_slot().lock()).await {
        Ok(mut slot) => slot.take(),
        Err(_) => {
            crate::log_message("warn", "[Sidecar] agent shutdown admission timed out");
            None
        }
    };
    if let Some(agent) = agent {
        stop_pro_session(agent).await;
    }
}

// ═══════════════════════════════════════════════════════════════════════
// Tests — reader_loop demux
// ═══════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    #[tokio::test]
    async fn search_quiescence_waits_for_dispatch_and_blocks_new_work() {
        use std::time::Duration;
        let semaphore = tokio::sync::Semaphore::new(super::POOL_CAPACITY);
        let active = semaphore.acquire().await.unwrap();
        assert!(super::acquire_search_worker_permits(&semaphore, Duration::from_millis(10)).await.is_err());
        drop(active);
        let guard = super::acquire_search_worker_permits(&semaphore, Duration::from_secs(1)).await.unwrap();
        assert!(semaphore.try_acquire().is_err());
        drop(guard);
        assert!(semaphore.try_acquire().is_ok());
    }
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    async fn fixture_pro_session() -> (super::ProSession, tokio::net::windows::named_pipe::NamedPipeClient, tokio::io::ReadHalf<tokio::net::windows::named_pipe::NamedPipeServer>, windows_sys::Win32::Foundation::HANDLE) {
        use std::{collections::HashMap, sync::Arc};
        use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        let name = super::random_pipe_name().unwrap();
        let server = ServerOptions::new().first_pipe_instance(true).create(&name).unwrap();
        let client = ClientOptions::new().open(&name).unwrap();
        server.connect().await.unwrap();
        let (read, write) = tokio::io::split(server);
        let mut command = tokio::process::Command::new("cmd.exe");
        command.args(["/C", "ping -n 30 127.0.0.1 >nul"]).kill_on_drop(true);
        let child = command.spawn().unwrap();
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, child.id().unwrap()) };
        assert!(!process.is_null());
        let session = super::ProSession { vault_runtime_version: None, write: Arc::new(tokio::sync::Mutex::new(write)), child,
            session_token: String::new(), inflight: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            scrub_progress: tokio::sync::watch::channel(()).1, reader: None, log_drains: vec![] };
        (session, client, read, process)
    }
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    #[tokio::test]
    async fn search_quiescence_stops_only_idle_worker_and_restores_admission() {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
        let (session, _client, _read, process) = fixture_pro_session().await;
        super::pro_session_pool().lock().await.push(super::PooledProSession { session, idle_until: std::time::Instant::now() + std::time::Duration::from_secs(30) });
        let guard = super::quiesce_idle_pro_for_search().await.unwrap();
        assert_eq!(unsafe { WaitForSingleObject(process, 5000) }, WAIT_OBJECT_0);
        assert!(super::pool_semaphore().try_acquire().is_err());
        drop(guard);
        assert!(super::pool_semaphore().try_acquire().is_ok());
        unsafe { CloseHandle(process); }
    }
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    #[tokio::test]
    async fn search_quiescence_survives_cancelled_waiter_until_blocking_work_finishes() {
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let waiter = tokio::spawn(async move {
            let guard = super::quiesce_idle_pro_for_search().await.unwrap();
            tokio::task::spawn_blocking(move || {
                let _guard = guard;
                ready_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                drop(_guard);
                done_tx.send(()).unwrap();
            }).await.unwrap();
        });
        ready_rx.await.unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(super::pool_semaphore().try_acquire().is_err());
        assert!(super::backup::admit().is_err());
        release_tx.send(()).unwrap();
        done_rx.await.unwrap();
        assert!(super::pool_semaphore().try_acquire().is_ok());
        assert!(super::backup::admit().is_ok());
    }
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    #[tokio::test]
    async fn search_quiescence_defers_active_backup_and_blocks_new_backup() {
        let active = super::backup::admit().unwrap();
        assert!(super::quiesce_idle_pro_for_search().await.is_err());
        drop(active);
        let guard = super::quiesce_idle_pro_for_search().await.unwrap();
        assert!(super::backup::admit().is_err());
        drop(guard);
        assert!(super::backup::admit().is_ok());
    }
    #[cfg(all(windows, feature = "experimental-encrypted-search"))]
    #[tokio::test]
    async fn search_quiescence_preserves_active_monitor_agent() {
        use windows_sys::Win32::{Foundation::{CloseHandle, WAIT_TIMEOUT}, System::Threading::WaitForSingleObject};
        let (session, _client, _read, process) = fixture_pro_session().await;
        *super::agent_session_slot().lock().await = Some(session);
        assert!(super::quiesce_idle_pro_for_search().await.is_err());
        assert_eq!(unsafe { WaitForSingleObject(process, 0) }, WAIT_TIMEOUT);
        let session = super::agent_session_slot().lock().await.take().unwrap();
        super::stop_pro_session(session).await;
        unsafe { CloseHandle(process); }
    }
    #[cfg(feature = "experimental-pq-pro-release")]
    #[test]
    fn hybrid_mode_does_not_apply_debug_hash_bypass() {
        assert!(super::verify_pro_binary_hash("").is_err());
    }
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn update_drain_keeps_dispatch_available_after_success_or_failure() {
        let directory = std::env::temp_dir().join(format!("pro-drain-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let target = directory.join("pro.exe");
        let marker = target.with_extension("maintenance");
        std::fs::write(&target, b"previous image").unwrap();
        assert!(!*shutdown_signal().borrow());
        for commit in [false, true] {
            let outcome: Result<(), &str> = async {
                let maintenance = crate::pro_install::update_guard::Maintenance::begin(&target)
                    .await
                    .unwrap();
                drain_pro_sessions_for_update(&maintenance).await;
                assert!(!*shutdown_signal().borrow(), "an update is not an app quit");
                assert!(
                    crate::pro_install::update_guard::operation_lease(Some(&target), &marker)
                        .is_err()
                );
                // Inject the installer's post-drain failure/commit boundary.
                // Separate replacement tests exercise the real atomic swap.
                if !commit {
                    return Err("replacement denied; previous image preserved");
                }
                Ok(())
            }
            .await;
            assert_eq!(outcome.is_ok(), commit);
            assert_eq!(std::fs::read(&target).unwrap(), b"previous image");
            let resumed = crate::pro_install::update_guard::operation_lease(Some(&target), &marker)
                .expect("success and failure must both permit the next operation");
            assert!(
                deadlines::while_open(shutdown_signal().subscribe(), async { true })
                    .await
                    .unwrap()
            );
            drop(resumed);
        }
        std::fs::remove_file(target).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn reverse_forensic_request_accepts_only_fixed_categories_and_shape() {
        for category in crate::backend::FLEET_FORENSIC_PROJECTION_REGISTRY {
            assert_eq!(
                fleet_forensic_projection_category(&serde_json::json!({
                    "category": category.id,
                    "full_detail": true
                }))
                .unwrap(),
                category.id
            );
        }
        for args in [
            serde_json::json!({}),
            serde_json::json!({ "category": "dns_cache" }),
            serde_json::json!({ "category": "dns_cache", "full_detail": false }),
            serde_json::json!({ "category": "dns_cache", "path": "C:\\sensitive" }),
            serde_json::json!({ "category": "dns_cache", "full_detail": true, "path": "C:\\sensitive" }),
            serde_json::json!({ "category": "arbitrary_command", "full_detail": true }),
            serde_json::json!(["dns_cache"]),
        ] {
            assert!(fleet_forensic_projection_category(&args).is_err());
        }
    }
    use tokio::io::AsyncWriteExt;
    use tokio::sync::mpsc;

    #[test]
    fn debug_dispatch_cannot_bypass_destructive_authorization() {
        for feature_id in [
            "lockdown",
            "full_lockdown",
            "run_destruct_step",
            "disk_delete_item",
            "delete_decoy",
            "internet_kill_switch_set",
        ] {
            assert!(!test_dispatch_allows(feature_id), "allowed {feature_id}");
        }
        assert!(test_dispatch_allows("get_decoy_recent"));
        for feature_id in [
            "clear_decoy_recent",
            "enable_last_access_tracking",
            "some_new_pro_command",
        ] {
            assert!(!test_dispatch_allows(feature_id), "allowed {feature_id}");
        }
    }

    #[test]
    fn vault_mount_mutations_have_a_bounded_wait_and_cannot_be_replayed() {
        for command in [
            "Mount-EncryptionVolume",
            "Mount-EncryptedVolume",
            "Dismount-EncryptionVolume",
            "Dismount-EncryptedVolume",
            "Dismount-AllEncryptionVolumes",
            "Dismount-AllEncryptedVolumes",
            "Set-EncryptionVolumePassword",
        ] {
            assert!(is_vault_mount_mutation(command));
            assert_eq!(
                request_timeout_for(command, &serde_json::Value::Null),
                Some(Duration::from_secs(180))
            );
        }
        assert!(!is_vault_mount_mutation("Get-EncryptedVolumeStatus"));
        assert!(!is_vault_mount_mutation("Test-EncryptionVolumePassword"));
        assert_eq!(
            request_timeout_for("Test-EncryptionVolumePassword", &serde_json::Value::Null),
            Some(Duration::from_secs(180))
        );
        assert!(!is_vault_mount_mutation("Mount-EncryptionVolume-Other"));
    }

    #[test]
    fn ordinary_pro_requests_keep_the_standard_timeout() {
        for feature_id in [
            "Create-EncryptionVolume-Other",
            "Mount-EncryptionVolume-Other",
            "Clear-EventLogs",
        ] {
            assert_eq!(
                request_timeout_for(feature_id, &serde_json::json!({ "SizeMB": 51200 })),
                Some(Duration::from_secs(120)),
                "{feature_id} must not receive the mount or creation timeout"
            );
        }
    }

    #[test]
    fn browser_cleanup_outlasts_the_standard_timeout() {
        assert_eq!(
            request_timeout_for("Clear-BrowserFootprints", &serde_json::Value::Null),
            Some(Duration::from_secs(15 * 60))
        );
    }


    #[test]
    fn vault_creation_requests_wait_in_proportion_to_the_outer_size() {
        let dual = serde_json::json!({ "HostSizeMB": 51200, "SecondSizeMB": 10240 });
        assert_eq!(
            request_timeout_for("Create-DualVolume", &dual),
            Some(Duration::from_secs(5_360))
        );
        let standard = serde_json::json!({ "SizeMB": 500 });
        assert_eq!(
            request_timeout_for("Create-EncryptionVolume", &standard),
            Some(Duration::from_secs(290))
        );
        let device = serde_json::json!({ "SizeMB": 0, "DeviceSizeBytes": 500u64 * 1024 * 1024 });
        assert_eq!(
            request_timeout_for("Create-EncryptionVolume", &device),
            Some(Duration::from_secs(290))
        );
        // The hidden size must never drive the wait.
        assert_eq!(
            request_timeout_for("Create-DualVolume", &serde_json::json!({ "HostSizeMB": 500, "SecondSizeMB": 51200 })),
            Some(Duration::from_secs(290))
        );
    }

    #[test]
    fn vault_creation_with_unreadable_size_still_outlasts_the_service_floor() {
        for args in [
            serde_json::Value::Null,
            serde_json::json!({}),
            serde_json::json!({ "SizeMB": "not a number" }),
            serde_json::json!({ "SizeMB": -5 }),
        ] {
            assert_eq!(
                request_timeout_for("Create-EncryptionVolume", &args),
                Some(Duration::from_secs(240))
            );
        }
        assert_eq!(
            request_timeout_for("Create-EncryptionVolume", &serde_json::json!({ "SizeMB": "500" })),
            Some(Duration::from_secs(290))
        );
    }

    #[test]
    fn stego_file_copies_receive_a_transfer_timeout() {
        for feature_id in [
            "Create-StegoMp4",
            "Extract-StegoMp4",
            "Attach-StegoContainer",
            "Restore-StegoContainer",
            "Refresh-StegoContainer",
            "backup_container_export",
            "backup_container_verify",
            "backup_generation_restore",
        ] {
            assert_eq!(
                request_timeout_for(feature_id, &serde_json::Value::Null),
                Some(Duration::from_secs(24 * 60 * 60)),
                "{feature_id} must not be cut off mid-copy"
            );
        }
    }

    #[test]
    fn failed_pro_spawn_is_suppressed_until_the_cooldown_expires() {
        let now = Instant::now();
        let retry_after = now + Duration::from_secs(60);

        assert!(pro_spawn_cooldown_error(now, Some(retry_after)).is_some());
        assert!(pro_spawn_cooldown_error(retry_after, Some(retry_after)).is_none());
        assert!(pro_spawn_cooldown_error(now, None).is_none());
    }

    #[test]
    fn pooled_workers_expire_at_the_idle_deadline() {
        let now = Instant::now();
        assert!(!pool_session_is_expired(now, now + PRO_POOL_IDLE_TIMEOUT));
        assert!(pool_session_is_expired(now, now));
        assert!(pool_session_is_expired(now, now - Duration::from_secs(1)));
    }

    #[test]
    fn agent_affine_covers_fleet_collectors_and_monitors() {
        // Fleet channel + every stateful collector/monitor must pin to the
        // agent process so a later status call sees the same in-memory state.
        for id in [
            "fleet_agent_configure",
            "fleet_agent_set_posture",
            "fleet_agent_request_unenroll",
            "start_argus_app_usage",
            "stop_argus_dlp",
            "argus_tamper_status",
            "get_argus_print_usb_recent",
            "record_argus_tamper_event",
            "argus_monitoring_mirror",
            "start_session_monitor",
            "stop_session_monitor",
            "session_monitor_status",
            // "Access & Session Monitor" (auth-anomaly) — its collector state +
            // the "access" Argus signals it enqueues must co-locate with the
            // fleet-agent that drains them (regression pin for the stranding fix).
            "start_auth_anomaly_monitor",
            "stop_auth_anomaly_monitor",
            "auth_anomaly_status",
            "get_auth_anomaly_recent",
            "clear_auth_anomaly_recent",
            "set_auth_anomaly_config",
            "start_decoy_monitor",
            "stop_decoy_monitor",
            "decoy_monitor_status",
            "enroll_decoy",
            "set_decoy_read_audit_enabled",
            "fleet_lab_join",
            "fleet_lab_cleanup",
        ] {
            assert!(is_agent_affine(id), "{id} should be agent-affine");
        }
        // Ordinary paid commands (incl. the parallel lockdown-cascade surfaces)
        // must NOT pin to the agent — they stay on the pool for parallelism.
        for id in [
            "Clear-DnsCache",
            "run_destruct_step",
            "vm_launch",
            "Set-AppCapabilityAccess",
        ] {
            assert!(!is_agent_affine(id), "{id} should NOT be agent-affine");
        }
        for id in [
            "monitoring_overview",
            "start_network_honeypot",
            "network_honeypot_status",
            "reconcile_network_honeypot",
            "stop_network_honeypot",
            "get_network_honeypot_recent",
            "add_network_honeypot_custom_port",
            "start_wifi_guard",
            "wifi_guard_status",
            "configure_wifi_guard",
            "stop_wifi_guard",
            "trust_wifi_guard_current",
            "start_usb_metering",
            "usb_hid_approval_gate_status",
            "start_ransomware_etw",
            "start_remote_access_monitor",
            "start_screen_capture_watch",
            "driver_watch_status",
            "remote_support_status",
            "start_canary_listener",
            "get_print_audit_status",
            "ink_receipt_status",
        ] {
            assert!(is_agent_affine(id), "{id} should be agent-affine");
        }
    }

    /// Drive `reader_loop` over an in-memory duplex pair. The test plays
    /// the role of Pro: it writes signed Responses and Notifications
    /// onto its end of the pipe; reader_loop reads them off the other
    /// end and routes Response → inflight oneshot, Notification → sink.
    ///
    /// Proves the core A-1 invariant: a Notification mid-stream does
    /// NOT block a concurrent Request/Response and does NOT consume the
    /// dispatcher's reply.
    #[tokio::test]
    async fn reader_demuxes_notification_and_response() {
        let token = "test-session-token";
        let (mut pro_side, free_side) = tokio::io::duplex(8192);

        // Inflight map with one pending dispatcher waiting for request_id = 7.
        let inflight: InflightMap = Arc::new(Mutex::new(HashMap::new()));
        let (resp_tx, resp_rx) = oneshot::channel();
        inflight.lock().await.insert(7, resp_tx);

        // Notification sink → mpsc so the test can assert what was emitted.
        let (notif_tx, mut notif_rx) = mpsc::unbounded_channel::<(String, serde_json::Value)>();
        let sink: NotificationSink = Box::new(move |event, payload| {
            // Ignore send error — the receiver outlives this closure in
            // the test, so this never fails in practice.
            let _ = notif_tx.send((event, payload));
        });

        // Spawn the reader, taking the free side of the duplex.
        let reader_inflight = inflight.clone();
        let reader_token = token.to_string();
        let reader_task = tokio::spawn(async move {
            reader_loop(free_side, reader_inflight, Zeroizing::new(reader_token), sink, None, false).await;
        });

        // Pro writes (in order):
        //   1. Notification — must hit the sink without touching inflight.
        //   2. Response(id=7) — must signal the dispatcher's oneshot.
        //   3. Notification — must hit the sink again, post-response.
        //   4. Bye — clean exit.
        let n1 = Envelope::Notification(Notification {
            event: "decoy-accessed".to_string(),
            payload: serde_json::json!({"path": "C:\\bait.docx"}),
        })
        .sign(token);
        write_envelope(&mut pro_side, &n1).await.unwrap();

        let resp = Envelope::Response(Response {
            request_id: 7,
            result: serde_json::json!({"ok": true, "code": 42}),
        })
        .sign(token);
        write_envelope(&mut pro_side, &resp).await.unwrap();

        let n2 = Envelope::Notification(Notification {
            event: "voice-lockdown-fired".to_string(),
            payload: serde_json::json!({"ts": 1234567890u64}),
        })
        .sign(token);
        write_envelope(&mut pro_side, &n2).await.unwrap();

        write_envelope(&mut pro_side, &Envelope::Bye).await.unwrap();
        pro_side.shutdown().await.unwrap();

        // Assert the dispatcher's oneshot fired with the right result.
        let received = resp_rx
            .await
            .expect("reader should have signalled the oneshot");
        assert_eq!(received.unwrap()["code"], 42);

        // Wait for reader to finish processing (Bye triggers exit).
        reader_task.await.unwrap();

        // Both notifications should have landed in the sink, in order.
        let first = notif_rx.recv().await.expect("first notification missing");
        assert_eq!(first.0, "decoy-accessed");
        assert_eq!(first.1["path"], "C:\\bait.docx");

        let second = notif_rx.recv().await.expect("second notification missing");
        assert_eq!(second.0, "voice-lockdown-fired");

        // Inflight map should be empty (cleared on reader exit).
        assert!(inflight.lock().await.is_empty());
    }

    /// When the reader exits (Bye / EOF / pipe close), it drains the
    /// inflight map so pending dispatchers see RecvError immediately
    /// instead of waiting until their per-call timeout fires.
    #[tokio::test]
    async fn reader_exit_unblocks_pending_dispatchers() {
        let token = "tk";
        let (pro_side, free_side) = tokio::io::duplex(1024);

        let inflight: InflightMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx_a, rx_a) = oneshot::channel::<Result<serde_json::Value, String>>();
        let (tx_b, rx_b) = oneshot::channel::<Result<serde_json::Value, String>>();
        inflight.lock().await.insert(1, tx_a);
        inflight.lock().await.insert(2, tx_b);

        let sink: NotificationSink = Box::new(|_, _| {});

        let reader_inflight = inflight.clone();
        let reader_token = token.to_string();
        let reader_task = tokio::spawn(async move {
            reader_loop(free_side, reader_inflight, Zeroizing::new(reader_token), sink, None, false).await;
        });

        // Close Pro's side → reader hits EOF and exits.
        drop(pro_side);
        reader_task.await.unwrap();

        // Both pending dispatchers see RecvError (Err on the recv side).
        assert!(rx_a.await.is_err());
        assert!(rx_b.await.is_err());
        assert!(inflight.lock().await.is_empty());
    }

    /// A frame with a bad HMAC tag (or unsigned post-handshake) must be
    /// dropped without signalling any dispatcher or sink. Reader keeps
    /// going so a single tampered frame doesn't kill the session.
    #[tokio::test]
    async fn reader_drops_unsigned_and_continues() {
        let token = "tk";
        let (mut pro_side, free_side) = tokio::io::duplex(2048);

        let inflight: InflightMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = oneshot::channel::<Result<serde_json::Value, String>>();
        inflight.lock().await.insert(5, tx);

        let (notif_tx, mut notif_rx) = mpsc::unbounded_channel::<(String, serde_json::Value)>();
        let sink: NotificationSink = Box::new(move |e, p| {
            let _ = notif_tx.send((e, p));
        });

        let reader_inflight = inflight.clone();
        let reader_token = token.to_string();
        let reader_task = tokio::spawn(async move {
            reader_loop(free_side, reader_inflight, Zeroizing::new(reader_token), sink, None, false).await;
        });

        // First frame: unsigned Response — reader must drop and keep reading.
        let bad = Envelope::Response(Response {
            request_id: 5,
            result: serde_json::json!("should-not-see-this"),
        });
        write_envelope(&mut pro_side, &bad).await.unwrap();

        // Second frame: properly signed Response with same id — this one
        // must succeed, proving the reader didn't wedge on the bad frame.
        let good = Envelope::Response(Response {
            request_id: 5,
            result: serde_json::json!("see-this"),
        })
        .sign(token);
        write_envelope(&mut pro_side, &good).await.unwrap();

        write_envelope(&mut pro_side, &Envelope::Bye).await.unwrap();
        pro_side.shutdown().await.unwrap();

        let got = rx.await.unwrap().unwrap();
        assert_eq!(got, serde_json::json!("see-this"));
        assert!(notif_rx.try_recv().is_err()); // no notifications emitted
        reader_task.await.unwrap();
    }
}
