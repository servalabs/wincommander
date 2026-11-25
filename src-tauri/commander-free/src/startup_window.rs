// SPDX-License-Identifier: AGPL-3.0-or-later
//! Reveal the desktop only after its startup content has been painted.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::Manager;

pub(crate) fn should_start_hidden(args: &[String], start_silently_at_sign_in: bool) -> bool {
    args.iter().any(|arg| arg == "--minimized")
        || (start_silently_at_sign_in && args.iter().any(|arg| arg == "--autostart"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartupReveal {
    Nothing,
    CalculatorGate,
    MainWindow,
}

pub(crate) fn startup_reveal(
    args: &[String],
    start_silently_at_sign_in: bool,
    hidden_mode: bool,
    calculator_mode: bool,
) -> StartupReveal {
    let foreground_launch = !should_start_hidden(args, start_silently_at_sign_in);
    // Safe Paste never brings the window forward, success or failure.
    if args.iter().any(|arg| arg == "--safe-paste") || !foreground_launch {
        StartupReveal::Nothing
    } else if calculator_mode {
        // The PIN gate is the only way in, so it appears even in hidden mode.
        StartupReveal::CalculatorGate
    } else if !hidden_mode || args.iter().any(|arg| arg == "--recovery-reveal") {
        StartupReveal::MainWindow
    } else {
        StartupReveal::Nothing
    }
}

pub(crate) fn should_hide_on_tray_click(visible: bool, minimized: bool) -> bool {
    visible && !minimized
}

pub(crate) fn recovery_url(mut url: tauri::Url, generation: u32) -> tauri::Url {
    // URLSearchParams.get reads the first value, so replace every stale generation.
    let retained: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "wc-startup-generation")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    url.query_pairs_mut()
        .extend_pairs(retained)
        .append_pair("wc-startup-generation", &generation.to_string());
    url
}

pub(crate) struct StartupWindow {
    armed: AtomicBool,
    ready: AtomicBool,
    warned: AtomicBool,
    recovery_scheduled: AtomicBool,
    recovery_started: AtomicBool,
    terminal_failure: AtomicBool,
    document_generation: Mutex<u32>,
}

impl StartupWindow {
    pub(crate) fn new() -> Self {
        Self {
            armed: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            warned: AtomicBool::new(false),
            recovery_scheduled: AtomicBool::new(false),
            recovery_started: AtomicBool::new(false),
            terminal_failure: AtomicBool::new(false),
            document_generation: Mutex::new(0),
        }
    }

    pub(crate) fn arm(&self) {
        self.armed.store(true, Ordering::Release);
    }

    pub(crate) fn reset_for_calculator(&self) {
        if let Ok(_generation) = self.document_generation.lock() {
            self.ready.store(false, Ordering::Release);
            self.warned.store(false, Ordering::Release);
        }
    }

    fn defer_reveal(&self) -> bool {
        // Readiness and reveal intent must be ordered: an early tray click
        // cannot be lost between the document's acknowledgement and its reveal.
        let Ok(_generation) = self.document_generation.lock() else {
            return true;
        };
        if self.is_ready() {
            return false;
        }
        self.arm();
        true
    }

    fn take_reveal(&self) -> bool {
        self.armed.swap(false, Ordering::AcqRel)
    }

    fn take_ready_reveal(&self) -> bool {
        let Ok(_generation) = self.document_generation.lock() else {
            return false;
        };
        self.is_ready() && self.take_reveal()
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    fn needs_warning(&self) -> bool {
        self.armed.load(Ordering::Acquire)
            && !self.is_ready()
            && !self.warned.swap(true, Ordering::AcqRel)
    }

    fn begin_recovery(&self) -> bool {
        self.armed.load(Ordering::Acquire)
            && !self.is_ready()
            && !self.recovery_started.swap(true, Ordering::AcqRel)
    }

    fn accept_ready(&self, generation: u32) -> bool {
        let Ok(current) = self.document_generation.lock() else {
            return false;
        };
        if *current != generation || self.terminal_failure.load(Ordering::Acquire) {
            return false;
        }
        self.ready.store(true, Ordering::Release);
        self.warned.store(false, Ordering::Release);
        true
    }

    fn accept_content_ready(
        &self,
        document_generation: u32,
        calculator_active: bool,
        active_calculator_generation: u32,
        content_calculator_generation: Option<u32>,
    ) -> bool {
        let expected = calculator_active.then_some(active_calculator_generation);
        content_calculator_generation == expected && self.accept_ready(document_generation)
    }

    pub(crate) fn invalidate_renderer(&self, reveal: bool, can_reload: bool) -> bool {
        let Ok(mut generation) = self.document_generation.lock() else {
            return false;
        };
        *generation += 1;
        self.ready.store(false, Ordering::Release);
        if reveal {
            self.arm();
        }
        self.recovery_scheduled.store(true, Ordering::Release);
        let retry = can_reload
            && !self.terminal_failure.load(Ordering::Acquire)
            && !self.recovery_started.swap(true, Ordering::AcqRel);
        self.terminal_failure.store(!retry, Ordering::Release);
        retry
    }

    pub(crate) fn replace_document(
        &self,
        navigate: impl FnOnce(u32) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut generation = self
            .document_generation
            .lock()
            .map_err(|error| error.to_string())?;
        if self.is_ready() || self.terminal_failure.load(Ordering::Acquire) {
            return Ok(());
        }
        let next_generation = *generation + 1;
        // A failed navigation leaves the original document eligible to become ready.
        navigate(next_generation)?;
        *generation = next_generation;
        Ok(())
    }

    pub(crate) fn fail_recovery_if_unready(&self) {
        let Ok(_generation) = self.document_generation.lock() else {
            return;
        };
        if !self.is_ready() {
            self.terminal_failure.store(true, Ordering::Release);
        }
    }
}

pub(crate) fn defer_failed_renderer(window: &tauri::WebviewWindow) -> bool {
    let Some(state) = window.try_state::<StartupWindow>() else {
        return false;
    };
    if !state.terminal_failure.load(Ordering::Acquire) {
        return false;
    }
    state.arm();
    warn_if_unready(window);
    true
}

/// Queue an explicit open request while keeping an unpainted window hidden.
pub(crate) fn defer_reveal_until_ready(window: &tauri::WebviewWindow) -> bool {
    let Some(state) = window.try_state::<StartupWindow>() else {
        return false;
    };
    if !state.defer_reveal() {
        return false;
    }
    if state.terminal_failure.load(Ordering::Acquire) {
        warn_if_unready(window);
        return true;
    }
    if !state.recovery_scheduled.swap(true, Ordering::AcqRel) {
        let target = window.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            recover_if_unready(&target).await;
        });
    }
    true
}

async fn reveal_armed_startup_window(window: &tauri::WebviewWindow) -> Result<bool, String> {
    let Some(state) = window.try_state::<StartupWindow>() else {
        return Ok(false);
    };
    if !state.take_ready_reveal() {
        return window.is_visible().map_err(|error| error.to_string());
    }
    if crate::calc_mode_active(window.app_handle()) {
        if let Err(error) = crate::startup_auth::enter_calculator_mode_with(window.clone(), true) {
            state.arm();
            return Err(error);
        }
        return window.is_visible().map_err(|error| error.to_string());
    }
    let mut result = crate::window_placement::show_maximized(window).await;
    // A display/session transition can briefly reject placement. Let Windows
    // finish processing it before reporting a persistent failure.
    if result.is_err() && !crate::calc_mode_active(window.app_handle()) {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        result = crate::window_placement::show_maximized(window).await;
    }
    if let Err(error) = result {
        // A lock may have superseded an already queued normal-window reveal.
        // The calculator owns the next reveal and must not expose a branded error.
        if crate::calc_mode_active(window.app_handle()) {
            return window.is_visible().map_err(|error| error.to_string());
        }
        state.arm();
        crate::log_message_src(
            "error",
            "core",
            &format!("[Startup] window reveal failed: {error}"),
        );
        #[cfg(debug_assertions)]
        eprintln!("[wincommander-dev-startup] window reveal failed: {error}");
        if !state.warned.swap(true, Ordering::AcqRel) {
            show_native_startup_error(&format!("WinCommander could not open its window. {error}"));
        }
        return Err(error);
    }
    if crate::calc_mode_active(window.app_handle()) {
        return window.is_visible().map_err(|error| error.to_string());
    }
    crate::set_wincommander_window_icon(window);
    let _ = window.set_focus();
    crate::startup_trace::milestone(window.app_handle(), "main_window_show_requested");
    Ok(true)
}

/// Recover a stalled first document once, without resetting settings or
/// revealing an unpainted/locked window. Never enter an infinite reload loop.
pub(crate) async fn recover_if_unready(window: &tauri::WebviewWindow) {
    let Some(state) = window.try_state::<StartupWindow>() else {
        return;
    };
    if !state.begin_recovery() {
        return;
    }
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        // Readiness may arrive while this callback is queued.
        if let Some(state) = target.try_state::<StartupWindow>() {
            if crate::calc_mode_active(target.app_handle()) {
                return;
            }
            if let Err(error) = state.replace_document(|generation| {
                let url =
                    recovery_url(target.url().map_err(|error| error.to_string())?, generation);
                crate::log_message_src(
                    "warn",
                    "core",
                    "[Startup] retrying stalled interface document once",
                );
                target.navigate(url).map_err(|error| error.to_string())
            }) {
                crate::log_message_src(
                    "error",
                    "core",
                    &format!("[Startup] interface retry failed: {error}"),
                );
            }
        }
    });
    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    if !crate::calc_mode_active(window.app_handle()) {
        warn_if_unready(window);
    }
}

#[tauri::command]
pub(crate) async fn startup_window_ready(
    window: tauri::WebviewWindow,
    is_light: bool,
    generation: Option<u32>,
    calculator_generation: Option<u32>,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("Startup readiness is only available to the main window".into());
    }
    let Some(state) = window.try_state::<StartupWindow>() else {
        return Ok(false);
    };
    // Hold the lock through validation and readiness publication so an old
    // document cannot acknowledge a newly entered calculator gate.
    let accepted = {
        let Some(calculator_state) = window.try_state::<crate::CalcModeState>() else {
            return Ok(false);
        };
        let Ok(calculator) = calculator_state.0.lock() else {
            return Ok(false);
        };
        state.accept_content_ready(
            generation.unwrap_or(0),
            calculator.active,
            calculator.generation,
            calculator_generation,
        )
    };
    if !accepted {
        return Ok(false);
    }
    let background = if is_light {
        tauri::window::Color(255, 255, 255, 255)
    } else {
        tauri::window::Color(10, 15, 18, 255)
    };
    if let Err(error) = window.set_background_color(Some(background)) {
        crate::log_message_src(
            "warn",
            "core",
            &format!("[Startup] native background update failed: {error}"),
        );
    }
    reveal_armed_startup_window(&window).await
}

/// A broken renderer cannot draw its own error. Never expose its blank HWND.
pub(crate) fn warn_if_unready(window: &tauri::WebviewWindow) {
    let Some(state) = window.try_state::<StartupWindow>() else {
        return;
    };
    if !state.needs_warning() {
        return;
    }
    crate::log_message_src(
        "error",
        "core",
        "[Startup] interface readiness was not received; blank window remains hidden",
    );
    show_native_startup_error("WinCommander could not finish loading its interface. The empty window has been kept hidden. Close WinCommander from its tray menu and reopen it. If this continues, repair or reinstall the application.");
}

fn show_native_startup_error(message: &str) {
    let message = message.to_owned();
    tauri::async_runtime::spawn_blocking(move || show_initialization_error(&message));
}

pub(crate) fn show_initialization_error(message: &str) {
    show_error_dialog(
        "WinCommander startup",
        &format!("{message}\nYour saved settings have not been reset. Close this message and retry opening WinCommander."),
    );
}

// Call before GUI setup or on a blocking worker; never wait for a dialog on the event thread.
pub(crate) fn show_error_dialog(title: &str, message: &str) {
    #[cfg(windows)]
    {
        let message: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(not(windows))]
    crate::log_message_src("error", "core", &format!("{title}: {message}"));
}

#[cfg(test)]
#[path = "startup_window_tests.rs"]
mod tests;
