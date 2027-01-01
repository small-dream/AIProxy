// Prevent Windows from allocating a console window for the release build. In
// debug builds the console subsystem is kept so logs printed to stdout/stderr
// remain visible during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// `ControlError` / the command-level `AppError` carry a structured JSON `details`
// value for the UI and the Agent. `serde_json` is built with `preserve_order`
// (so rewritten request/response bodies keep their key order), which grows
// `Value` past clippy's 128-byte `result_large_err` threshold. Boxing those
// fields would ripple through every command signature to save nothing at runtime:
// these are cold, one-per-failure results, not hot-loop values.
#![allow(clippy::result_large_err)]

// Pull the `t!` translation macro into crate-wide scope so any module (e.g.
// `menu`) can invoke it directly via bare `t!(...)`, and load compiled-in menu
// translations from src-tauri/locales/*.yml with an English fallback.
// clippy flags this as "unused `#[macro_use]` import" — a false positive: it
// does not track the bare `t!` calls in `menu.rs`. The allow is scoped to this
// item only (not crate-wide) so genuine unused imports elsewhere are still
// caught. Do NOT remove the import: the build relies on it across platforms.
#[allow(unused_imports)]
#[macro_use]
extern crate rust_i18n;

rust_i18n::i18n!("locales", fallback = "en");

mod agent_control;
mod agent_control_listener;
mod agent_grants;
mod agent_replay;
mod agent_rules;
mod agent_send;
mod agent_status;
mod agent_throttling;
mod automation;
mod bootstrap;
mod commands;
#[cfg(test)]
mod contract_parity_tests;
mod dev_logger;
mod menu;
mod port_manager;
mod session_stats;
mod system_proxy;
mod system_proxy_recovery;
mod update_proxy;
mod window_state;
mod workspace;

use bootstrap::AppState;
use dev_logger::write_stderr_line;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use system_proxy::restore_system_proxy;
use tauri::{Manager, RunEvent};
use window_state::{
    persist_main_window_state, register_main_window_state_tracking,
    restore_or_initialize_main_window_state, schedule_main_window_state_restore,
};

static SHUTDOWN_CLEANUP_STARTED: AtomicBool = AtomicBool::new(false);

/// Open persistent state only after the single-instance plugin has had a chance
/// to reject a duplicate process. `AppState::new` clears startup session data,
/// so doing this before that check could erase the running instance's sessions.
fn initialize_app_state() -> Result<AppState, String> {
    match session_stats::initialize() {
        Ok(Some(path)) => {
            tracing::info!(
                component = "desktop.app",
                event = "session_stats_initialized",
                stats_file = %path.display(),
                "session_stats_initialized"
            );
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(
                component = "desktop.app",
                event = "session_stats_init_failed",
                error = %error,
                "session_stats_init_failed"
            );
        }
    }

    let db_connection = aiproxy_db::connection::open_database().map_err(|error| {
        tracing::error!(
            component = "desktop.app",
            event = "database_open_failed",
            error = %error,
            "database_open_failed"
        );
        write_stderr_line(&format!(
            "level=ERROR component=desktop.app event=database_open_failed error=\"{error}\""
        ));
        format!("open AIProxy database: {error}")
    })?;
    tracing::info!(
        component = "desktop.app",
        event = "database_opened",
        "database_opened"
    );

    let body_store_dir = aiproxy_db::connection::resolve_db_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("aiproxy"))
        .join("bodies");
    let body_store = aiproxy_db::body_store::BodyStore::new(body_store_dir);
    if let Err(error) = body_store.ensure_dir() {
        tracing::error!(
            component = "desktop.app",
            event = "body_store_init_failed",
            error = %error,
            "body_store_init_failed"
        );
    }

    let app_state = AppState::new(Arc::new(Mutex::new(db_connection)), Arc::new(body_store));
    app_state.set_launch_source(if std::env::args().any(|arg| arg == "--agent-launched") {
        "agent"
    } else {
        "user"
    });

    // Seed default workspace to DB if empty. Fail-closed on poison: skip the
    // whole block (the is_empty read + the conditional upsert write) rather
    // than risk writing through a poisoned Connection.
    if let Ok(conn) = crate::bootstrap::lock_recovery::lock_db_best_effort(
        app_state.read_db_connection(),
        "startup_seed",
    ) {
        // is_empty now propagates DB errors (M5). On error we conservatively
        // skip seeding: writing a default row when the emptiness check itself
        // failed could overwrite or duplicate existing data on a transient
        // (e.g. busy/locked) DB. Log a structured warn and leave DB untouched.
        let needs_seed = match aiproxy_db::workspaces::is_empty(&conn) {
            Ok(empty) => empty,
            Err(error) => {
                tracing::warn!(
                    component = "desktop.app",
                    event = "workspace_is_empty_check_failed",
                    error = %error,
                    "failed to check workspaces; skipping default seed to avoid overwrite"
                );
                false
            }
        };
        if needs_seed {
            let default_ws = app_state.read_workspace_manager().list();
            if let Some(ws) = default_ws.first() {
                let row = aiproxy_db::workspaces::WorkspaceRow {
                    id: ws.id.clone(),
                    name: ws.name.clone(),
                    proxy_port: ws.proxy_port,
                    ssl_enabled: ws.ssl_enabled,
                    http2_enabled: ws.http2_enabled,
                    system_proxy_enabled: ws.system_proxy_enabled,
                    verify_upstream_tls: ws.verify_upstream_tls,
                    tls_verify_hosts: serde_json::to_string(&ws.tls_verify_hosts)
                        .unwrap_or_else(|_| "[]".to_string()),
                    ssl_blind_hosts: serde_json::to_string(&ws.ssl_blind_hosts)
                        .unwrap_or_else(|_| "[]".to_string()),
                    // A freshly seeded workspace has no upstream proxy; empty
                    // string is the "never configured" sentinel.
                    upstream_proxy: ws
                        .upstream_proxy
                        .as_ref()
                        .and_then(|settings| serde_json::to_string(settings).ok())
                        .unwrap_or_default(),
                    // Likewise unconfigured, which resolves to the recommended
                    // exclusions rather than to an empty policy.
                    ssl_proxying: ws
                        .ssl_proxying
                        .as_ref()
                        .and_then(|settings| serde_json::to_string(settings).ok())
                        .unwrap_or_default(),
                    storage_path: ws.storage_path.clone(),
                    created_at: ws.created_at.clone(),
                    updated_at: ws.updated_at.clone(),
                };
                if let Err(error) = aiproxy_db::workspaces::upsert_workspace(&conn, &row) {
                    tracing::error!(
                        component = "desktop.app",
                        event = "seed_default_workspace_failed",
                        error = %error,
                        "seed_default_workspace_failed"
                    );
                }
            }
        }
    }

    Ok(app_state)
}

/// Initialize persistent state, running the independent system-proxy recovery
/// only when startup initialization fails and directory ownership is held.
fn initialize_app_state_or_recover<T>(
    ownership: Option<&agent_control_listener::DesktopOwner>,
    initialize: impl FnOnce() -> Result<T, String>,
    recover: impl FnOnce(),
) -> Result<T, String> {
    if ownership.is_none() {
        return Err("desktop data directory ownership was not acquired".to_string());
    }
    match initialize() {
        Ok(value) => Ok(value),
        Err(error) => {
            recover();
            Err(error)
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Err(error) = dev_logger::initialize() {
        write_stderr_line(&format!(
            "level=ERROR component=desktop.app event=logger_init_failed error=\"{error}\""
        ));
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            agent_control::get_recent_agent_control_actions,
            agent_control::clear_agent_rules,
            agent_grants::list_agent_access_grants,
            agent_grants::approve_agent_access_grant,
            agent_grants::deny_agent_access_grant,
            agent_grants::revoke_agent_access_grant,
            commands::get_bootstrap_status,
            commands::list_sessions,
            commands::list_encrypted_tunnels,
            commands::get_session_detail,
            commands::get_session_detail_content,
            commands::list_session_completion_records,
            commands::list_protobuf_descriptor_sets,
            commands::import_protobuf_descriptor_set,
            commands::import_protobuf_proto_file,
            commands::delete_protobuf_descriptor_set,
            commands::list_protobuf_message_types,
            commands::list_protobuf_session_bindings,
            commands::confirm_protobuf_session_binding,
            commands::delete_protobuf_session_binding,
            commands::decode_session_protobuf,
            commands::list_live_grpc_frames,
            commands::get_live_grpc_frame,
            commands::start_grpc_client_call,
            commands::send_grpc_client_message,
            commands::half_close_grpc_client_call,
            commands::cancel_grpc_client_call,
            commands::clear_sessions,
            commands::delete_sessions,
            commands::delete_sessions_except,
            commands::set_focused_hosts,
            commands::get_insights,
            commands::start_proxy,
            commands::stop_proxy,
            commands::test_upstream_proxy,
            commands::default_ssl_proxying_exclusions,
            commands::enable_system_proxy,
            commands::disable_system_proxy,
            commands::get_port_occupant,
            commands::kill_proxy_port_process,
            commands::save_text_file,
            commands::write_har_export,
            commands::pick_and_read_har_file,
            commands::pick_and_read_rules_file,
            commands::pick_attachment_file,
            commands::save_media_file,
            commands::save_response_files,
            commands::get_certificate_status,
            commands::diagnose_certificate_setup,
            commands::generate_root_certificate,
            commands::remove_certificate_trust,
            commands::open_certificate_install_guide,
            commands::launch_certificate_installer,
            commands::list_android_adb_devices,
            commands::install_android_certificate_via_adb,
            commands::list_ios_simulators,
            commands::install_ios_certificate_via_simulator,
            commands::set_android_proxy_via_adb,
            commands::clear_android_proxy_via_adb,
            commands::list_harmony_hdc_devices,
            commands::install_harmony_certificate_via_hdc,
            commands::get_local_ip,
            commands::send_composed_request,
            commands::list_breakpoint_rules,
            commands::set_breakpoint_rules,
            commands::resolve_breakpoint,
            commands::list_rewrite_rules,
            commands::save_rewrite_rule,
            commands::list_map_rules,
            commands::save_map_rule,
            commands::list_script_rules,
            commands::save_script_rule,
            commands::pick_and_read_script_file,
            commands::delete_rule,
            commands::bulk_update_rules,
            commands::list_dns_mappings,
            commands::save_dns_mapping,
            commands::list_script_session_trace,
            commands::list_rewrite_session_trace,
            commands::list_map_session_trace,
            commands::list_throttle_session_trace,
            commands::list_throttled_session_ids,
            commands::list_throttle_profiles,
            commands::list_throttle_rules,
            commands::list_agent_throttle_endpoints,
            commands::count_agent_throttle_endpoints,
            commands::stop_agent_throttle_endpoints,
            commands::save_throttle_profile,
            commands::save_throttle_rule,
            commands::delete_throttle_rule,
            commands::set_active_throttle_profile,
            commands::get_throttle_runtime_stats,
            commands::list_workspaces,
            commands::create_workspace,
            commands::load_workspace,
            commands::update_workspace,
            commands::list_ws_messages,
            commands::get_ws_connection_status,
            commands::inject_ws_message,
            commands::search_ws_messages,
            commands::list_api_collections,
            commands::upsert_api_collection,
            commands::delete_api_collection,
            commands::list_api_collection_items,
            commands::get_api_collection_item,
            commands::upsert_api_collection_item,
            commands::delete_api_collection_item,
            commands::move_api_collection_item,
            commands::move_api_collection,
            commands::save_session_to_collection,
            commands::list_api_environments,
            commands::upsert_api_environment,
            commands::delete_api_environment,
            commands::list_api_environment_variables,
            commands::set_api_environment_variables,
            commands::list_api_global_variables,
            commands::set_api_global_variables,
            commands::batch_execute_collection_items,
            commands::get_ai_settings,
            commands::save_ai_settings,
            commands::test_ai_connection,
            commands::get_agent_access_settings,
            commands::update_agent_access_settings,
            commands::revoke_agent_control_permissions,
            commands::pick_automation_approved_root,
            commands::list_automation_changes,
            commands::get_automation_change,
            commands::rollback_automation_change,
            commands::promote_automation_change,
            commands::clear_agent_automation,
            commands::test_agent_access,
            commands::install_agent_skill,
            commands::install_agent_client_config,
            commands::remove_agent_client_config,
            commands::get_agent_audit_log,
            commands::summarize_session_diff,
            commands::get_app_build_info,
            commands::get_update_proxy,
            commands::show_log_file,
            commands::set_menu_locale,
        ])
        .setup(|app| {
            // Two simultaneous launches can both pass the platform single-instance check.
            // Claim the data directory before resetting grants, sessions or IPC discovery.
            let directory = aiproxy_db::connection::resolve_db_dir()?;
            let Some(owner) = agent_control_listener::DesktopOwner::claim(&directory)? else {
                tracing::info!(event = "desktop_already_running", "desktop_already_running");
                std::process::exit(0);
            };
            if aiproxy_db::connection::is_headless_dir(&directory) {
                return Err(std::io::Error::other(
                    "desktop data directory belongs to aiproxy-capture",
                )
                .into());
            }
            app.manage(owner);
            let app_state_result = initialize_app_state_or_recover(
                Some(app.state::<agent_control_listener::DesktopOwner>().inner()),
                initialize_app_state,
                || system_proxy_recovery::recover_pending_snapshot_without_state(app.handle()),
            );
            let app_state = app_state_result.map_err(std::io::Error::other)?;
            if let Err(error) = aiproxy_db::connection::resolve_db_dir()
                .map_err(|error| error.to_string())
                .and_then(|data_dir| agent_grants::initialize(&data_dir))
            {
                tracing::warn!(
                    component = "desktop.agent_grants",
                    event = "grant_store_initialize_failed",
                    error = %error,
                    "grant_store_initialize_failed"
                );
            }
            let _ = app.manage(Arc::new(app_state));
            let state = app.state::<Arc<AppState>>();
            state.set_app_handle(app.handle().clone());
            if let Err(error) = state.recover_automation_changes() {
                tracing::error!(
                    component = "desktop.automation",
                    event = "automation_recovery_failed",
                    error = %error.message,
                    "automation_recovery_failed"
                );
                // Recovery can fail on a mixed change; still publish the DB
                // view so Agent rules keep their exact host locks.
                if let Err(publish_error) = state.republish_automation_runtime() {
                    tracing::error!(
                        component = "desktop.automation",
                        event = "automation_republish_failed",
                        error = %publish_error.message,
                        "automation_republish_failed"
                    );
                }
            }
            automation::spawn_automation_maintenance(Arc::clone(state.inner()));
            agent_status::write_from_state(&state);
            agent_status::spawn_heartbeat(Arc::clone(state.inner()));
            system_proxy_recovery::restore_pending_snapshot_on_startup(app.handle(), &state);

            // Keep AIProxy-managed Skills current even when the user never
            // opens Settings. Custom Skills and missing files are untouched.
            commands::auto_update_managed_agent_skills();

            // Build the initial menu in the persisted (or default "system") language.
            // apply_locale resolves `system` via sys-locale, set_locale, and rebuilds;
            // all failures are logged best-effort inside it.
            let menu_preference = menu::load_menu_locale().unwrap_or_else(|| "system".to_string());
            menu::apply_locale(app.handle(), &menu_preference);
            menu::register_menu_event_handler(app.handle());

            let window = app
                .get_webview_window("main")
                .expect("main window should exist");
            // Tauri derives the default window icon from the FIRST frame of
            // `icons/icon.ico` (see tauri-codegen's `CachedIcon::new_ico`), which
            // is 16x16. Windows upscales that HICON to the 24/36/48 px taskbar
            // and Alt+Tab sizes and renders a blurry icon on anything above 100%
            // display scaling (tauri-apps/tauri#14596). Apply a 48 px source
            // explicitly so the shell only ever scales DOWN at the common DPIs;
            // the multi-size .ico stays as the executable/Explorer icon.
            // Cosmetic only: never let an icon failure abort startup.
            if let Err(error) = window.set_icon(tauri::include_image!("icons/48x48.png")) {
                tracing::warn!(
                    component = "desktop.app",
                    event = "window_icon_apply_failed",
                    error = %error,
                    "window_icon_apply_failed"
                );
            }
            #[cfg(not(target_os = "macos"))]
            window.set_decorations(false)?;
            register_main_window_state_tracking(&window);
            restore_or_initialize_main_window_state(&window);
            let _ = window.unminimize();
            window.show()?;
            let _ = window.set_focus();
            schedule_main_window_state_restore(&window);

            // Publish the Agent control descriptor only after startup recovery
            // and window initialization complete. An on-demand Agent launch
            // waits for this descriptor, so this ordering prevents its first
            // write from racing the pending system-proxy restore.
            if let Err(error) = agent_control::start(app.handle()) {
                tracing::error!(
                    component = "desktop.agent_control",
                    event = "control_server_start_failed",
                    error = %error,
                    "control_server_start_failed"
                );
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build AIProxy desktop application");

    app.run(|app_handle, event| match event {
        // ExitRequested: the user asked to close the app but the process is not
        // exiting yet and the window may still be on screen. Keep this arm LIGHT
        // so the GUI does not freeze. We only persist the window geometry here
        // (cheap, needs a live window). The expensive cleanup — proxy runtime
        // shutdown and synchronous `networksetup` restore calls on macOS — runs
        // in the `Exit` arm below, where the process is truly terminating.
        RunEvent::ExitRequested { .. } => {
            persist_window_geometry(app_handle);
        }
        // Exit: the event loop is terminating. This is the right place for the
        // heavy synchronous cleanup (proxy restore spawns `networksetup` several
        // times on macOS; runtime shutdown blocks on async work). The window is
        // already going away, so a brief blocking finalize here does not freeze
        // a visible GUI.
        RunEvent::Exit => {
            run_heavy_shutdown_cleanup(app_handle);
        }
        _ => {}
    });
}

fn main() {
    run();
}

/// Light, window-dependent work that must run while the main window still
/// exists (before `Exit`). Called from `RunEvent::ExitRequested`.
fn persist_window_geometry(app_handle: &tauri::AppHandle) {
    if let Some(window) = app_handle.get_webview_window("main") {
        persist_main_window_state(&window);
    }
}

/// Heavy shutdown cleanup: proxy runtime teardown + system proxy restore.
/// Runs once from `RunEvent::Exit` (process truly exiting). The
/// `SHUTDOWN_CLEANUP_STARTED` guard makes it idempotent if `Exit` is reached
/// through multiple paths.
fn run_heavy_shutdown_cleanup(app_handle: &tauri::AppHandle) {
    if SHUTDOWN_CLEANUP_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }

    agent_control::shutdown();
    if let Err(error) = agent_grants::clear() {
        tracing::warn!(
            component = "desktop.agent_grants",
            event = "grant_store_clear_failed",
            error = %error,
            "grant_store_clear_failed"
        );
    }
    let app_state = Arc::clone(app_handle.state::<Arc<AppState>>().inner());
    agent_status::write_shutdown(&app_state);
    let workspace_id = app_state
        .read_status()
        .active_workspace_id
        .unwrap_or_else(|| "default".to_string());

    tracing::info!(
        component = "desktop.app",
        event = "shutdown_cleanup_started",
        workspace_id = %workspace_id,
        "shutdown_cleanup_started"
    );

    // P1-1/0-A: tear down the runtime and restore the system proxy under the
    // same lifecycle locks as enable/start/stop (`proxy_op_lock` ->
    // `system_proxy_op_lock`), with a bounded wait per lock so a hung platform
    // command cannot block exit forever. The helper only calls lock-free
    // internals, so running it from the exit hook cannot re-enter a held lock
    // or deadlock. Pending-file cleanup (including the clear-failure warning)
    // runs inside the helper while the lifecycle locks are still held.
    let _cleanup_outcome = tauri::async_runtime::block_on(commands::run_proxy_shutdown_cleanup(
        Arc::clone(&app_state),
        workspace_id.clone(),
        restore_system_proxy,
        || system_proxy_recovery::clear_pending_snapshot(app_handle),
    ));

    // Clear session data on exit (safety net for cases where startup cleanup misses stale data)
    app_state.clear_session_storage();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn startup_without_data_directory_ownership_does_not_initialize_or_recover() {
        let initialize_calls = Cell::new(0);
        let recovery_calls = Cell::new(0);
        let result = initialize_app_state_or_recover::<()>(
            None,
            || {
                initialize_calls.set(initialize_calls.get() + 1);
                Ok(())
            },
            || recovery_calls.set(recovery_calls.get() + 1),
        );

        assert!(result.unwrap_err().contains("ownership"));
        assert_eq!(initialize_calls.get(), 0);
        assert_eq!(recovery_calls.get(), 0);
    }

    #[test]
    fn database_open_failures_run_independent_recovery_once_and_keep_the_error() {
        let owner_dir = tempfile::tempdir().unwrap();
        let owner = agent_control_listener::DesktopOwner::claim(owner_dir.path())
            .unwrap()
            .expect("first owner claim succeeds");

        for error in [
            format!(
                "open AIProxy database: {}",
                aiproxy_db::DbError::Connection("unable to open database file".to_string())
            ),
            format!(
                "open AIProxy database: {}",
                aiproxy_db::DbError::MigrationFailed("simulated migration failure".to_string())
            ),
            format!(
                "open AIProxy database: {}",
                aiproxy_db::DbError::SchemaTooNew {
                    found: 2,
                    supported: 1
                }
            ),
        ] {
            let initialize_calls = Cell::new(0);
            let recovery_calls = Cell::new(0);
            let result = initialize_app_state_or_recover::<()>(
                Some(&owner),
                || {
                    initialize_calls.set(initialize_calls.get() + 1);
                    Err(error.clone())
                },
                || recovery_calls.set(recovery_calls.get() + 1),
            );

            assert_eq!(result.unwrap_err(), error);
            assert_eq!(initialize_calls.get(), 1);
            assert_eq!(recovery_calls.get(), 1);
        }
    }

    #[test]
    fn successful_startup_does_not_run_the_database_failure_recovery() {
        let owner_dir = tempfile::tempdir().unwrap();
        let owner = agent_control_listener::DesktopOwner::claim(owner_dir.path())
            .unwrap()
            .expect("first owner claim succeeds");
        let recovery_calls = Cell::new(0);

        let result = initialize_app_state_or_recover::<()>(
            Some(&owner),
            || Ok(()),
            || recovery_calls.set(recovery_calls.get() + 1),
        );

        assert!(result.is_ok());
        assert_eq!(recovery_calls.get(), 0);
    }
}
