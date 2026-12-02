//! Bounded health checks keep an unavailable provider distinct from zero matches.
use std::process::Stdio;
use std::time::Duration;

const HEALTH_TIMEOUT: Duration = Duration::from_secs(1);
const READINESS_ATTEMPTS: usize = 16;
const DATABASE_PROBE: [&str; 6] = ["-timeout", "500", "-n", "1", "-get-result-count", "*"];
const UNAVAILABLE: &str = "Filename search engine is still loading or not responding. Wait for Everything to finish indexing, then retry the search. If this continues, start the Everything service and reopen Everything under this Windows account.";
const QUERY_TIMEOUT: &str =
    "Filename search timed out. The engine is responding; try a narrower query or fewer filters.";
#[cfg(windows)]
pub(super) const ELEVATED_ES_REFUSED: &str = "Filename search is unavailable while WinCommander runs as administrator: es.exe must be signed by voidtools and installed in an administrator-only folder such as Program Files.";
static START_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Unavailable,
    Timeout,
    Other(String),
}

trait Executor {
    async fn run(&self, args: &[String], timeout: Duration) -> Result<Vec<u8>, Failure>;
    async fn recover(&self) -> bool;
    async fn pause(&self);
}

async fn probe(executor: &impl Executor) -> Result<(), Failure> {
    let args = DATABASE_PROBE.map(str::to_owned);
    let bytes = executor.run(&args, HEALTH_TIMEOUT).await?;
    // Everything can answer a version probe before its database accepts queries.
    if !matches!(String::from_utf8_lossy(&bytes).trim(), "0" | "1") {
        return Err(Failure::Unavailable);
    }
    Ok(())
}

async fn ready(executor: &impl Executor) -> Result<(), String> {
    match probe(executor).await {
        Ok(()) => return Ok(()),
        Err(Failure::Other(message)) => return Err(message),
        Err(_) => {}
    }
    if executor.recover().await {
        // Poll readiness, not a blind delay followed by a successful empty query.
        for _ in 0..READINESS_ATTEMPTS {
            executor.pause().await;
            match probe(executor).await {
                Ok(()) => return Ok(()),
                Err(Failure::Other(message)) => return Err(message),
                Err(_) => {}
            }
        }
    }
    Err(UNAVAILABLE.into())
}

async fn search_with(
    executor: &impl Executor,
    args: &[String],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    // Every internal query includes ES's database-load timeout. Its successful
    // reply proves readiness; a separate one-second version gate can reject
    // a working engine under load before the real query gets its budget.
    match executor.run(args, timeout).await {
        Ok(bytes) => Ok(bytes),
        Err(Failure::Other(message)) => Err(message),
        // Never repeat an expensive query after its timeout. A cheap health
        // probe distinguishes a hung engine from a slow query/filter.
        Err(Failure::Timeout) => match probe(executor).await {
            Ok(()) => Err(QUERY_TIMEOUT.into()),
            Err(_) => Err(UNAVAILABLE.into()),
        },
        // Retry a disconnected query only after bounded same-session recovery.
        Err(Failure::Unavailable) => {
            ready(executor).await?;
            executor
                .run(args, timeout)
                .await
                .map_err(|error| match error {
                    Failure::Other(message) => message,
                    _ => UNAVAILABLE.into(),
                })
        }
    }
}

pub(super) async fn search(
    executable: &str,
    args: &[String],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    search_with(&ProcessExecutor(executable, true), args, timeout).await
}

/// The flag requires an elevated process to verify `es.exe` before each spawn;
/// only tests that stand in a shell for the CLI turn it off.
struct ProcessExecutor<'a>(&'a str, bool);

impl Executor for ProcessExecutor<'_> {
    async fn run(&self, args: &[String], timeout: Duration) -> Result<Vec<u8>, Failure> {
        // Held until this query finishes so the checked file is what runs.
        #[cfg(windows)]
        let _pinned = if !self.1 || crate::process_privileges::current_process_elevation() == Ok(false) {
            None
        } else {
            Some(
                super::everything_startup::verify_for_elevated_spawn(std::path::Path::new(self.0))
                    .ok_or_else(|| Failure::Other(ELEVATED_ES_REFUSED.into()))?,
            )
        };
        let mut command = tokio::process::Command::new(self.0);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Dropping a timed-out wait kills this ES client, never Everything.
        command.kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let child = command
            .spawn()
            .map_err(|e| Failure::Other(format!("Failed to run filename search: {e}")))?;
        let output = tokio::time::timeout(timeout, child.wait_with_output())
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|e| Failure::Other(format!("Failed to run filename search: {e}")))?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let message = if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        };
        let message = String::from_utf8_lossy(message);
        if matches!(output.status.code(), Some(7 | 8))
            || message.to_lowercase().contains("ipc not found")
        {
            return Err(Failure::Unavailable);
        }
        Err(Failure::Other(format!(
            "Filename search failed (exit {}): {}",
            output.status,
            message.trim()
        )))
    }

    async fn recover(&self) -> bool {
        #[cfg(not(windows))]
        return false;
        #[cfg(windows)]
        {
            let Ok(_guard) = tokio::time::timeout(HEALTH_TIMEOUT, START_LOCK.lock()).await else {
                return false;
            };
            // Another search may have started the same-session client while we waited.
            if probe(self).await.is_ok() {
                return true;
            }
            // Existing token only: no elevation, service reconfiguration or restarts.
            // A denied start still allows an already-running service/client to recover.
            let service = tokio::task::spawn_blocking(start_existing_service);
            let _ = tokio::time::timeout(HEALTH_TIMEOUT, service).await;
            let startup = tokio::task::spawn_blocking(super::everything_startup::start);
            launch_can_be_pending(startup, HEALTH_TIMEOUT).await
        }
    }

    async fn pause(&self) {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(windows)]
async fn launch_can_be_pending(launch: tokio::task::JoinHandle<bool>, deadline: Duration) -> bool {
    // A blocking signature check continues after its initial wait expires.
    match tokio::time::timeout(deadline, launch).await {
        Ok(result) => result.unwrap_or(false),
        Err(_) => true,
    }
}

#[cfg(windows)]
fn start_existing_service() {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, StartServiceW, SC_MANAGER_CONNECT,
        SERVICE_START,
    };
    let name: Vec<u16> = "Everything\0".encode_utf16().collect();
    unsafe {
        let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return;
        }
        let service = OpenServiceW(manager, name.as_ptr(), SERVICE_START);
        if !service.is_null() {
            StartServiceW(service, 0, std::ptr::null());
            CloseServiceHandle(service);
        }
        CloseServiceHandle(manager);
    }
}

#[cfg(test)]
#[path = "everything_engine_tests.rs"]
mod tests;
