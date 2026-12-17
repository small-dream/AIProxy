//! `set_menu_locale` command — thin Tauri surface over `crate::menu::apply_locale`.
//!
//! The command is infallible by design: it returns unit, so the frontend `invoke`
//! never rejects. All failures are logged best-effort inside `apply_locale`.

use tauri::{AppHandle, Runtime};

/// Push the current display-language preference to the native (macOS) menu so it
/// rebuilds in the right language. `preference` is the 3-state LanguagePreference
/// (`"en" | "system" | "zh-CN"`); Rust resolves `system` via sys-locale.
#[tauri::command]
pub async fn set_menu_locale<R: Runtime>(app: AppHandle<R>, preference: String) {
    // P1-3: `apply_locale` persists the preference to disk (`create_dir_all` +
    // `std::fs::write`) and on macOS rebuilds the native menu. Offload it so
    // the IPC path does not perform file I/O. The command stays infallible by
    // design: `apply_locale` logs persistence/menu failures internally and a
    // blocking-pool join failure is logged here instead of rejecting IPC.
    if let Err(error) = super::common::run_blocking_command("set_menu_locale", move || {
        crate::menu::apply_locale(&app, &preference);
        Ok(())
    })
    .await
    {
        tracing::warn!(
            component = "desktop.menu",
            event = "set_menu_locale_blocking_failed",
            error = %error,
            "set_menu_locale_blocking_failed"
        );
    }
}
