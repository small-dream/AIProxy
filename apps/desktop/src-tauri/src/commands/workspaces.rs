use super::common::*;

#[tauri::command]
pub fn list_workspaces(state: State<'_, Arc<AppState>>) -> Result<Vec<WorkspaceData>, String> {
    // Kept synchronous (P1-3 allowlist): clones the small in-memory workspace
    // list; no DB/file access. DB writes happen in `create_workspace` /
    // `update_workspace`, which are async and offload to the blocking pool.
    let workspaces = state.read_workspace_manager().list();
    if workspaces.is_empty() {
        return Err(app_error(
            ERR_INTERNAL,
            "Could not load workspace settings. Restart AIProxy after checking storage.",
        ));
    }
    Ok(workspaces)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkspaceInput {
    pub name: String,
    pub proxy_port: u16,
    pub ssl_enabled: Option<bool>,
    pub http2_enabled: Option<bool>,
}

#[tauri::command]
pub async fn create_workspace(
    input: CreateWorkspaceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<WorkspaceData, String> {
    let ssl_enabled = input.ssl_enabled.unwrap_or(true);
    let http2_enabled = input.http2_enabled.unwrap_or(true);

    tracing::info!(
        component = "desktop.commands",
        event = "create_workspace_requested",
        name = %input.name,
        port = %input.proxy_port,
        ssl_enabled = %ssl_enabled,
        http2_enabled = %http2_enabled,
        "create_workspace_requested"
    );

    let manager = state.read_workspace_manager();
    let workspace = crate::workspace::WorkspaceManager::new_workspace(
        input.name,
        input.proxy_port,
        ssl_enabled,
        http2_enabled,
    );

    // Publish only after SQLite accepts the new row.
    let app_state = Arc::clone(state.inner());
    let workspace_for_db = workspace.clone();
    run_blocking_command("create_workspace", move || {
        let conn_guard = app_state.lock_db_for_ipc()?;
        let row = aiproxy_db::workspaces::WorkspaceRow {
            id: workspace_for_db.id.clone(),
            name: workspace_for_db.name.clone(),
            proxy_port: workspace_for_db.proxy_port,
            ssl_enabled: workspace_for_db.ssl_enabled,
            http2_enabled: workspace_for_db.http2_enabled,
            system_proxy_enabled: workspace_for_db.system_proxy_enabled,
            verify_upstream_tls: workspace_for_db.verify_upstream_tls,
            // Serialize the IPC-facing Vec<String> into the JSON-encoded TEXT
            // column the DB row expects.
            tls_verify_hosts: serde_json::to_string(&workspace_for_db.tls_verify_hosts)
                .unwrap_or_else(|_| "[]".to_string()),
            ssl_blind_hosts: serde_json::to_string(&workspace_for_db.ssl_blind_hosts)
                .unwrap_or_else(|_| "[]".to_string()),
            // Empty string = never configured, which is what a fresh workspace
            // is. Serialization cannot realistically fail for this shape, but
            // degrade to "not configured" rather than aborting the create.
            upstream_proxy: workspace_for_db
                .upstream_proxy
                .as_ref()
                .and_then(|settings| serde_json::to_string(settings).ok())
                .unwrap_or_default(),
            ssl_proxying: workspace_for_db
                .ssl_proxying
                .as_ref()
                .and_then(|settings| serde_json::to_string(settings).ok())
                .unwrap_or_default(),
            storage_path: workspace_for_db.storage_path.clone(),
            created_at: workspace_for_db.created_at.clone(),
            updated_at: workspace_for_db.updated_at.clone(),
        };
        if let Err(error) = aiproxy_db::workspaces::upsert_workspace(&conn_guard, &row) {
            tracing::error!(
                component = "desktop.commands",
                event = "create_workspace_db_failed",
                workspace_id = %workspace_for_db.id,
                error = %error,
                "create_workspace_db_failed"
            );
            return Err(app_error(
                ERR_INTERNAL,
                format!("create_workspace: {error}"),
            ));
        }
        manager.insert(workspace_for_db);
        Ok(())
    })
    .await?;

    tracing::info!(
        component = "desktop.commands",
        event = "create_workspace_succeeded",
        workspace_id = %workspace.id,
        "create_workspace_succeeded"
    );
    Ok(workspace)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadWorkspaceInput {
    pub workspace_id: String,
}

#[tauri::command]
pub fn load_workspace(
    input: LoadWorkspaceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<WorkspaceData, String> {
    // Kept synchronous (P1-3 allowlist): looks up and clones one in-memory
    // workspace record; no DB/file access.
    tracing::info!(
        component = "desktop.commands",
        event = "load_workspace_requested",
        workspace_id = %input.workspace_id,
        "load_workspace_requested"
    );

    let workspace = state
        .read_workspace_manager()
        .load(&input.workspace_id)
        .ok_or_else(|| {
            app_error(
                ERR_INVALID_INPUT,
                format!("Workspace {} was not found.", input.workspace_id),
            )
        })?;

    tracing::info!(
        component = "desktop.commands",
        event = "load_workspace_succeeded",
        workspace_id = %workspace.id,
        name = %workspace.name,
        "load_workspace_succeeded"
    );

    Ok(workspace)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWorkspaceInput {
    pub workspace_id: String,
    pub name: Option<String>,
    pub proxy_port: Option<u16>,
    pub ssl_enabled: Option<bool>,
    pub http2_enabled: Option<bool>,
    /// H3: enable/disable upstream TLS certificate verification for new
    /// connections in this workspace. None ⇒ leave unchanged.
    pub verify_upstream_tls: Option<bool>,
    /// H3: hostnames always TLS-verified even when verify_upstream_tls is
    /// false. None ⇒ leave unchanged. This is the array form (matches the
    /// `Workspace.tlsVerifyHosts` frontend contract); the command serializes
    /// it to the JSON-encoded TEXT column.
    pub tls_verify_hosts: Option<Vec<String>>,
    /// Hostnames for which SSL decryption is disabled while the workspace
    /// `ssl_enabled` switch stays on (privacy / certificate-pinning escape
    /// hatch). None ⇒ leave unchanged. Array form matching
    /// `Workspace.sslBlindHosts`.
    pub ssl_blind_hosts: Option<Vec<String>>,
    /// Upstream (chained) proxy settings. None ⇒ leave unchanged. Sending a
    /// value with `enabled: false` keeps the settings but routes directly, so
    /// the user can toggle the chain off without retyping the configuration.
    /// Takes effect on the next proxy start/restart.
    pub upstream_proxy: Option<aiproxy_proxy_core::UpstreamProxySettings>,
    /// Per-host SSL proxying policy. None ⇒ leave unchanged. Takes effect on
    /// the next proxy start/restart.
    pub ssl_proxying: Option<aiproxy_proxy_core::SslProxyingSettings>,
}

#[tauri::command]
pub async fn update_workspace(
    input: UpdateWorkspaceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<WorkspaceData, String> {
    let _guard = state.proxy_op_lock().lock().await;
    update_workspace_impl(input, Arc::clone(state.inner())).await
}

pub(crate) async fn update_workspace_impl(
    input: UpdateWorkspaceInput,
    state: Arc<AppState>,
) -> Result<WorkspaceData, String> {
    tracing::info!(
        component = "desktop.commands",
        event = "update_workspace_requested",
        workspace_id = %input.workspace_id,
        "update_workspace_requested"
    );

    // Serialize read/modify/publish with standalone system proxy toggles.
    let write_guard = Arc::clone(state.system_proxy_op_lock()).lock_owned().await;

    // Persist to DB on the blocking pool. The DB column stores tls_verify_hosts
    // as a JSON-encoded string; serialize the array form here.
    let tls_verify_hosts_json = input
        .tls_verify_hosts
        .as_ref()
        .map(|hosts| serde_json::to_string(hosts).unwrap_or_else(|_| "[]".to_string()));
    let ssl_blind_hosts_json = input
        .ssl_blind_hosts
        .as_ref()
        .map(|hosts| serde_json::to_string(hosts).unwrap_or_else(|_| "[]".to_string()));
    // `None` here means "field not present in this update", which the DB layer
    // reads as "keep the stored value" — distinct from an explicitly disabled
    // configuration, which serializes to a JSON object with `enabled: false`.
    // A serialization failure must surface, not silently write `""` — the
    // empty string is the DB's "never configured" marker and would turn a
    // failed save into a settings reset.
    let upstream_proxy_json = match input.upstream_proxy.as_ref() {
        Some(settings) => Some(serde_json::to_string(settings).map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("serialize upstream proxy settings: {error}"),
            )
        })?),
        None => None,
    };
    let ssl_proxying_json = match input.ssl_proxying.as_ref() {
        Some(settings) => Some(serde_json::to_string(settings).map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("serialize SSL proxying settings: {error}"),
            )
        })?),
        None => None,
    };

    let app_state = Arc::clone(&state);
    run_blocking_command("update_workspace", move || {
        // The IPC future can be cancelled after dispatch. Keep ownership
        // until both the database write and snapshot publication finish.
        let _write_guard = write_guard;
        let conn_guard = app_state.lock_db_for_ipc()?;
        // Read the snapshot after earlier database writers have published
        // any changes, including a cancelled system proxy toggle.
        let manager = app_state.read_workspace_manager();
        let workspace = manager
            .prepare_update(
                &input.workspace_id,
                input.name.clone(),
                input.proxy_port,
                input.ssl_enabled,
                input.http2_enabled,
                input.verify_upstream_tls,
                input.tls_verify_hosts,
                input.ssl_blind_hosts,
                input.upstream_proxy,
                input.ssl_proxying,
            )
            .map_err(|error| app_error(ERR_INVALID_INPUT, error))?;
        if let Err(error) = aiproxy_db::workspaces::update_workspace(
            &conn_guard,
            &input.workspace_id,
            input.name.as_deref(),
            input.proxy_port,
            input.ssl_enabled,
            input.http2_enabled,
            input.verify_upstream_tls,
            tls_verify_hosts_json.as_deref(),
            ssl_blind_hosts_json.as_deref(),
            upstream_proxy_json.as_deref(),
            ssl_proxying_json.as_deref(),
            &workspace.updated_at,
        ) {
            tracing::error!(
                component = "desktop.commands",
                event = "update_workspace_db_failed",
                workspace_id = %input.workspace_id,
                error = %error,
                "update_workspace_db_failed"
            );
            return Err(app_error(
                ERR_INTERNAL,
                format!("update_workspace: {error}"),
            ));
        }
        manager
            .restore(&workspace)
            .map_err(|error| app_error(ERR_INTERNAL, error))?;
        tracing::info!(
            component = "desktop.commands",
            event = "update_workspace_succeeded",
            workspace_id = %workspace.id,
            "update_workspace_succeeded"
        );
        Ok(workspace)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn state_with_upstream(raw: &str) -> (Arc<AppState>, tempfile::TempDir) {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled,
             upstream_proxy, storage_path, created_at, updated_at)
             VALUES ('default', 'Test', 8888, 0, 0, ?1, '', '', '')",
            [raw],
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let body_store = Arc::new(aiproxy_db::body_store::BodyStore::new(
            directory.path().join("bodies"),
        ));
        (
            Arc::new(AppState::new(Arc::new(Mutex::new(conn)), body_store)),
            directory,
        )
    }

    #[test]
    fn workspace_edits_are_not_visible_while_sqlite_is_blocked_or_after_failure() {
        use std::task::{Context, Waker};

        tauri::async_runtime::block_on(async {
            let (state, _directory) = state_with_upstream(
                r#"{"enabled":true,"protocol":"http","host":"proxy.test","port":8080}"#,
            );
            let input = serde_json::from_value(serde_json::json!({
                "workspaceId": "default",
                "upstreamProxy": aiproxy_proxy_core::UpstreamProxySettings::default(),
            }))
            .unwrap();
            let manager = state.read_workspace_manager();
            let mut write = Box::pin(update_workspace_impl(input, Arc::clone(&state)));
            let enabled = || {
                manager
                    .load_for_start("default")
                    .unwrap()
                    .upstream_proxy
                    .unwrap()
                    .enabled
            };

            {
                let db = state.lock_db_for_ipc().unwrap();
                db.execute_batch(
                    "CREATE TRIGGER reject_edit BEFORE UPDATE ON workspaces
                    BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
                )
                .unwrap();
                let mut cx = Context::from_waker(Waker::noop());
                assert!(std::future::Future::poll(write.as_mut(), &mut cx).is_pending());
                assert!(state.system_proxy_op_lock().try_lock().is_err());
                assert!(enabled());
            }
            assert!(write.await.is_err());
            assert!(enabled());
        });
    }

    #[test]
    fn cancelled_workspace_save_holds_its_write_lock_through_publication() {
        use std::task::{Context, Waker};

        tauri::async_runtime::block_on(async {
            let (state, _directory) = state_with_upstream("");
            let first = serde_json::from_value(serde_json::json!({
                "workspaceId": "default", "proxyPort": 8111,
            }))
            .unwrap();
            let second = serde_json::from_value(serde_json::json!({
                "workspaceId": "default", "http2Enabled": false,
            }))
            .unwrap();
            let mut write = Box::pin(update_workspace_impl(first, Arc::clone(&state)));

            {
                let _db = state.lock_db_for_ipc().unwrap();
                let mut cx = Context::from_waker(Waker::noop());
                assert!(std::future::Future::poll(write.as_mut(), &mut cx).is_pending());
                drop(write);
                assert!(state.system_proxy_op_lock().try_lock().is_err());
            }
            update_workspace_impl(second, Arc::clone(&state))
                .await
                .unwrap();

            let workspace = state
                .read_workspace_manager()
                .load_for_start("default")
                .unwrap();
            assert_eq!(workspace.proxy_port, 8111);
            assert!(!workspace.http2_enabled);
        });
    }

    #[test]
    fn corrupt_upstream_must_be_repaired_explicitly_before_start() {
        tauri::async_runtime::block_on(async {
            let (state, _directory) = state_with_upstream("{invalid");
            let manager = state.read_workspace_manager();
            let update = |value| {
                update_workspace_impl(serde_json::from_value(value).unwrap(), Arc::clone(&state))
            };
            let start = crate::commands::StartProxyInput {
                workspace_id: "default".to_string(),
                port: Some(8888),
                enable_ssl: Some(false),
                enable_http2: Some(false),
            };

            let error = crate::commands::start_proxy_impl(start, Arc::clone(&state))
                .await
                .unwrap_err();

            assert!(error.contains("upstreamProxy"));
            assert!(!error.contains("{invalid"));
            assert!(!state.read_status().running);
            update(serde_json::json!({"workspaceId": "default", "proxyPort": 8181}))
                .await
                .unwrap();
            assert!(manager.load_for_start("default").is_err());
            let row = aiproxy_db::workspaces::load_workspace(
                &state.lock_db_for_ipc().unwrap(),
                "default",
            )
            .unwrap()
            .unwrap();
            assert_eq!(row.upstream_proxy, "{invalid");
            update(serde_json::json!({
                "workspaceId": "default",
                "upstreamProxy": aiproxy_proxy_core::UpstreamProxySettings::default(),
            }))
            .await
            .unwrap();
            assert_eq!(manager.load_for_start("default").unwrap().proxy_port, 8181);
        });
    }

    #[test]
    fn workspace_load_error_does_not_leave_a_startable_default() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled,
             storage_path, created_at, updated_at) VALUES ('default', 'Test', 'bad', 0, 0, '', '', '')",
            [],
        ).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let body_store = Arc::new(aiproxy_db::body_store::BodyStore::new(
            directory.path().join("bodies"),
        ));

        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        assert!(state
            .read_workspace_manager()
            .load_for_start("default")
            .is_err());
    }
}
