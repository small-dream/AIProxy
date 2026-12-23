//! Establishment and cleanup of an Android-to-loopback capture path over
//! `adb reverse`.

use crate::{Adb, AdbError, Result};

/// The device and proxy checks that do not need the bound loopback port yet.
///
/// Keep this value alive between proxy startup and [`Self::start`]; starting
/// the proxy does not touch the device, so a failed bind leaves no cleanup.
#[derive(Debug)]
pub struct UsbCapturePlan {
    adb: Adb,
    serial: String,
    device_port: Option<u16>,
}

/// Result of one best-effort reverse-mapping cleanup.
///
/// ADB can only remove a mapping by its device port; it has no conditional
/// compare-and-remove operation. `warnings` records both an observed
/// replacement that was preserved and the unavoidable residual race after the
/// final ownership check.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReverseCleanupReport {
    pub removed: bool,
    pub warnings: Vec<String>,
}

/// Result of cleaning up both parts of a USB capture session.
#[derive(Debug, Default)]
pub struct UsbCleanupReport {
    pub errors: Vec<AdbError>,
    pub warnings: Vec<String>,
}

impl UsbCapturePlan {
    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn device_port(&self) -> Option<u16> {
        self.device_port
    }

    /// Establish the reverse mapping and write the device proxy. `host_port`
    /// is the actual bound port of the loopback proxy.
    pub fn start(self, host_port: u16) -> Result<UsbProxySession> {
        let device_port = self.device_port.unwrap_or(host_port);
        ensure_ports(host_port, device_port)?;

        // Recheck immediately before mutation: the proxy bind can take long
        // enough for the device or its settings to change.
        if self.adb.read_proxy(&self.serial)?.is_some() {
            return Err(AdbError::ActiveProxy);
        }
        let endpoint = format!("tcp:{device_port}");
        if self
            .adb
            .list_reverse(&self.serial)?
            .iter()
            .any(|mapping| mapping.device_endpoint == endpoint)
        {
            return Err(AdbError::ReverseMappingExists {
                serial: self.serial,
                device_port,
            });
        }

        let mut session = UsbProxySession {
            adb: self.adb,
            serial: self.serial,
            device_port,
            host_port,
            proxy_address: String::new(),
            reverse_owned: false,
            proxy_owned: false,
        };
        session
            .adb
            .add_reverse(&session.serial, session.device_port, session.host_port)?;
        session.reverse_owned = true;

        match session
            .adb
            .set_proxy(&session.serial, "127.0.0.1", session.device_port)
        {
            Ok(address) => {
                session.proxy_address = address;
                session.proxy_owned = true;
                Ok(session)
            }
            Err(cause) => {
                let mut cleanup = Vec::new();
                if let Err(error) = session.remove_reverse() {
                    cleanup.push(error.to_string());
                }
                if cleanup.is_empty() {
                    Err(cause)
                } else {
                    Err(AdbError::RollbackFailed {
                        cause: Box::new(cause),
                        cleanup: cleanup.join("; "),
                    })
                }
            }
        }
    }
}

/// Select a device and check that USB capture would not overwrite an existing
/// proxy or reverse mapping. No device state is changed here.
pub fn prepare_usb_capture(
    adb: &Adb,
    requested_serial: Option<&str>,
    device_port: Option<u16>,
) -> Result<UsbCapturePlan> {
    if let Some(port) = device_port {
        ensure_ports(1, port)?;
    }
    let serial = adb.resolve_device(requested_serial)?;
    if adb.read_proxy(&serial)?.is_some() {
        return Err(AdbError::ActiveProxy);
    }
    if let Some(port) = device_port {
        let endpoint = format!("tcp:{port}");
        if adb
            .list_reverse(&serial)?
            .iter()
            .any(|mapping| mapping.device_endpoint == endpoint)
        {
            return Err(AdbError::ReverseMappingExists {
                serial,
                device_port: port,
            });
        }
    }
    Ok(UsbCapturePlan {
        adb: adb.clone(),
        serial,
        device_port,
    })
}

/// Owns only the state that AIProxy changed. Proxy cleanup and reverse
/// cleanup are separate so the caller can clear the proxy before draining
/// in-flight requests and remove the transport afterwards.
#[derive(Debug)]
pub struct UsbProxySession {
    adb: Adb,
    serial: String,
    device_port: u16,
    host_port: u16,
    proxy_address: String,
    reverse_owned: bool,
    proxy_owned: bool,
}

impl UsbProxySession {
    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn device_port(&self) -> u16 {
        self.device_port
    }

    pub fn host_port(&self) -> u16 {
        self.host_port
    }

    pub fn proxy_address(&self) -> &str {
        &self.proxy_address
    }

    /// Clear the device proxy only when it still contains the value written by
    /// this session. A value changed by the user is left untouched.
    pub fn restore_proxy(&mut self) -> Result<()> {
        if !self.proxy_owned {
            return Ok(());
        }
        let current = self.adb.read_proxy(&self.serial)?;
        match current {
            None => {
                self.proxy_owned = false;
                Ok(())
            }
            Some(value) if value == self.proxy_address => {
                self.adb.clear_proxy(&self.serial)?;
                self.proxy_owned = false;
                Ok(())
            }
            Some(_) => {
                self.proxy_owned = false;
                Ok(())
            }
        }
    }

    /// Best-effort removal of the reverse mapping.
    ///
    /// The mapping is checked twice immediately before removal and is skipped
    /// with a warning if it visibly changed. This cannot be atomic: ADB's
    /// `reverse --remove` addresses only the device port, so a replacement
    /// between the final check and the command can still be removed. A
    /// successful removal always reports that limitation, and a mapping that
    /// appears after removal is left in place and reported.
    pub fn remove_reverse(&mut self) -> Result<ReverseCleanupReport> {
        if !self.reverse_owned {
            return Ok(ReverseCleanupReport::default());
        }
        let device_endpoint = format!("tcp:{}", self.device_port);
        let host_endpoint = format!("tcp:{}", self.host_port);
        match self.reverse_mapping_state(&device_endpoint, &host_endpoint)? {
            None => {
                self.reverse_owned = false;
                Ok(ReverseCleanupReport::default())
            }
            Some(ReverseMappingState::Owned) => {
                // Confirm immediately before the destructive command. This
                // narrows the race but cannot eliminate it.
                match self.reverse_mapping_state(&device_endpoint, &host_endpoint)? {
                    None => {
                        self.reverse_owned = false;
                        Ok(ReverseCleanupReport::default())
                    }
                    Some(ReverseMappingState::Changed { current }) => {
                        self.reverse_owned = false;
                        Ok(skipped_replacement(device_endpoint, current))
                    }
                    Some(ReverseMappingState::Owned) => {
                        self.adb.remove_reverse(&self.serial, self.device_port)?;
                        self.reverse_owned = false;
                        let mut report = ReverseCleanupReport {
                            removed: true,
                            warnings: vec![format!(
                                "adb reverse removal is best-effort: ADB cannot atomically compare and remove mappings, so a mapping for {device_endpoint} replaced between the final check and removal may have been removed."
                            )],
                        };
                        match self.adb.list_reverse(&self.serial) {
                            Ok(mappings) => {
                                if mappings.iter().any(|mapping| {
                                    mapping.device_endpoint == device_endpoint
                                }) {
                                    report.warnings.push(format!(
                                        "a new adb reverse mapping for {device_endpoint} appeared during cleanup; AIProxy left it in place."
                                    ));
                                }
                            }
                            Err(error) => report.warnings.push(format!(
                                "could not verify whether a new adb reverse mapping appeared for {device_endpoint} after removal: {error}"
                            )),
                        }
                        Ok(report)
                    }
                }
            }
            Some(ReverseMappingState::Changed { current }) => {
                self.reverse_owned = false;
                Ok(skipped_replacement(device_endpoint, current))
            }
        }
    }

    /// Run both cleanup steps independently and return every failure.
    pub fn cleanup(&mut self) -> UsbCleanupReport {
        let mut report = UsbCleanupReport::default();
        if let Err(error) = self.restore_proxy() {
            report.errors.push(error);
        }
        match self.remove_reverse() {
            Ok(removed) => report.warnings.extend(removed.warnings),
            Err(error) => report.errors.push(error),
        }
        report
    }

    fn reverse_mapping_state(
        &self,
        device_endpoint: &str,
        expected_host_endpoint: &str,
    ) -> Result<Option<ReverseMappingState>> {
        let mappings = self.adb.list_reverse(&self.serial)?;
        Ok(mappings
            .iter()
            .find(|mapping| mapping.device_endpoint == device_endpoint)
            .map(|mapping| {
                if mapping.host_endpoint == expected_host_endpoint {
                    ReverseMappingState::Owned
                } else {
                    ReverseMappingState::Changed {
                        current: mapping.host_endpoint.clone(),
                    }
                }
            }))
    }
}

enum ReverseMappingState {
    Owned,
    Changed { current: String },
}

fn skipped_replacement(device_endpoint: String, current: String) -> ReverseCleanupReport {
    ReverseCleanupReport {
        removed: false,
        warnings: vec![format!(
            "adb reverse mapping for {device_endpoint} now targets {current}, so AIProxy left the new mapping in place."
        )],
    }
}

fn ensure_ports(host_port: u16, device_port: u16) -> Result<()> {
    if host_port == 0 {
        return Err(AdbError::InvalidInput(
            "host proxy port must be between 1 and 65535.".to_string(),
        ));
    }
    if device_port == 0 {
        return Err(AdbError::InvalidInput(
            "device port must be between 1 and 65535.".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::test_support::{adb_with, args, fail, ok};

    const SERIAL: &str = "SERIAL";
    const DEVICES: &str =
        "List of devices attached\nSERIAL device product:test model:Pixel_8 device:test transport_id:1\n";

    #[derive(Default)]
    struct FakeDevice {
        proxy: Option<String>,
        mappings: BTreeMap<u16, u16>,
        fail_read_proxy: bool,
        fail_set_proxy: bool,
        fail_clear_proxy: bool,
        fail_reverse_list: bool,
        fail_add_reverse: bool,
        fail_remove_reverse: bool,
        /// Replace the mapping after returning one `--list` snapshot. The
        /// returned snapshot still contains the previous host endpoint.
        replace_mapping_after_list: Option<(u16, u16)>,
        /// Replace the mapping immediately before `--remove` runs. This models
        /// the residual window after the final ownership check.
        replace_mapping_before_remove: Option<(u16, u16)>,
        /// Add a new mapping immediately after this session's mapping is removed.
        recreate_mapping_after_remove: Option<(u16, u16)>,
        calls: Vec<Vec<String>>,
    }

    fn fake() -> (Adb, Arc<Mutex<FakeDevice>>) {
        let state = Arc::new(Mutex::new(FakeDevice::default()));
        let handler_state = Arc::clone(&state);
        let (adb, _runner) = adb_with(move |raw| {
            let call = args(raw);
            let mut state = handler_state.lock().unwrap();
            state.calls.push(call.clone());

            if call == ["devices", "-l"] {
                return ok(DEVICES);
            }
            if call.len() >= 2 && call[0] == "-s" && call[1] != SERIAL {
                panic!("unexpected device serial in {call:?}");
            }
            if call.len() == 7
                && call[2] == "shell"
                && call[3..7] == ["settings", "get", "global", "http_proxy"]
            {
                if state.fail_read_proxy {
                    return fail("error: device offline");
                }
                let value = state.proxy.clone().unwrap_or_else(|| "null".to_string());
                return ok(&format!("{value}\n"));
            }
            if call.len() == 8
                && call[2] == "shell"
                && call[3..7] == ["settings", "put", "global", "http_proxy"]
            {
                let value = &call[7];
                if value == ":0" {
                    if state.fail_clear_proxy {
                        return fail("java.lang.SecurityException: Permission denial ... WRITE_SECURE_SETTINGS");
                    }
                    state.proxy = None;
                    return ok("");
                }
                if state.fail_set_proxy {
                    return fail(
                        "java.lang.SecurityException: Permission denial ... WRITE_SECURE_SETTINGS",
                    );
                }
                state.proxy = Some(value.clone());
                return ok("");
            }
            if call.len() == 4 && call[2] == "reverse" && call[3] == "--list" {
                if state.fail_reverse_list {
                    return fail("error: device offline");
                }
                let mut stdout = String::new();
                for (device_port, host_port) in &state.mappings {
                    stdout.push_str(&format!("{SERIAL} tcp:{device_port} tcp:{host_port}\n"));
                }
                if let Some((device_port, host_port)) = state.replace_mapping_after_list.take() {
                    state.mappings.insert(device_port, host_port);
                }
                return ok(&stdout);
            }
            if call.len() == 5 && call[2] == "reverse" && call[3] != "--remove" {
                if state.fail_add_reverse {
                    return fail("adb: error: cannot bind listener: Address already in use");
                }
                let device_port = tcp_port(&call[3]);
                let host_port = tcp_port(&call[4]);
                state.mappings.insert(device_port, host_port);
                return ok("");
            }
            if call.len() == 5 && call[2] == "reverse" && call[3] == "--remove" {
                if state.fail_remove_reverse {
                    return fail("error: device offline");
                }
                let device_port = tcp_port(&call[4]);
                if let Some((device_port, host_port)) = state.replace_mapping_before_remove.take() {
                    state.mappings.insert(device_port, host_port);
                }
                if state.mappings.remove(&device_port).is_none() {
                    return fail("adb: error: listener not found");
                }
                if let Some((device_port, host_port)) = state.recreate_mapping_after_remove.take() {
                    state.mappings.insert(device_port, host_port);
                }
                return ok("");
            }
            panic!("unexpected adb call: {call:?}");
        });
        (adb, state)
    }

    fn tcp_port(endpoint: &str) -> u16 {
        endpoint
            .strip_prefix("tcp:")
            .expect("tcp endpoint")
            .parse()
            .expect("port")
    }

    #[test]
    fn capture_plan_creates_reverse_then_writes_proxy_and_cleans_up() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        assert_eq!(plan.serial(), SERIAL);
        assert_eq!(plan.device_port(), Some(9001));

        let mut session = plan.start(8888).unwrap();
        assert_eq!(session.serial(), SERIAL);
        assert_eq!(session.device_port(), 9001);
        assert_eq!(session.host_port(), 8888);
        assert_eq!(session.proxy_address(), "127.0.0.1:9001");
        {
            let state = state.lock().unwrap();
            assert_eq!(state.proxy.as_deref(), Some("127.0.0.1:9001"));
            assert_eq!(state.mappings.get(&9001), Some(&8888));
            // The reverse mapping must exist before the device is told to use it.
            let add = state
                .calls
                .iter()
                .position(|call| {
                    call.len() == 5
                        && call[..3] == ["-s", SERIAL, "reverse"]
                        && call[3] != "--remove"
                })
                .unwrap();
            let put = state
                .calls
                .iter()
                .position(|call| call.len() == 8 && call[3] == "settings" && call[4] == "put")
                .unwrap();
            assert!(add < put);
        }

        session.restore_proxy().unwrap();
        let cleanup = session.remove_reverse().unwrap();
        assert!(cleanup.removed);
        assert!(cleanup
            .warnings
            .iter()
            .any(|warning| warning.contains("cannot atomically compare and remove")));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert!(state.mappings.is_empty());
    }

    #[test]
    fn capture_plan_uses_the_bound_port_as_the_default_device_port() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let session = plan.start(18888).unwrap();
        assert_eq!(session.device_port(), 18888);
        assert_eq!(session.proxy_address(), "127.0.0.1:18888");
        let state = state.lock().unwrap();
        assert_eq!(state.mappings.get(&18888), Some(&18888));
        assert_eq!(state.proxy.as_deref(), Some("127.0.0.1:18888"));
    }

    #[test]
    fn active_proxy_is_refused_before_changing_the_device() {
        let (adb, state) = fake();
        state.lock().unwrap().proxy = Some("10.0.0.2:8080".to_string());
        let error = prepare_usb_capture(&adb, None, None).unwrap_err();
        assert!(matches!(error, AdbError::ActiveProxy));
        let state = state.lock().unwrap();
        assert!(state.mappings.is_empty());
        assert_eq!(state.proxy.as_deref(), Some("10.0.0.2:8080"));
        assert!(!state
            .calls
            .iter()
            .any(|call| call.iter().any(|arg| arg == "reverse")));
    }

    #[test]
    fn existing_reverse_mapping_is_refused() {
        let (adb, state) = fake();
        state.lock().unwrap().mappings.insert(9000, 9000);
        let error = prepare_usb_capture(&adb, None, Some(9000)).unwrap_err();
        assert!(matches!(
            error,
            AdbError::ReverseMappingExists {
                ref serial,
                device_port: 9000,
            } if serial == SERIAL
        ));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);

        drop(state);
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        state.lock().unwrap().mappings.insert(8888, 9999);
        let error = plan.start(8888).unwrap_err();
        assert!(matches!(
            error,
            AdbError::ReverseMappingExists {
                device_port: 8888,
                ..
            }
        ));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert_eq!(state.mappings.get(&8888), Some(&9999));
    }

    #[test]
    fn plan_rechecks_proxy_after_the_proxy_is_bound() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        state.lock().unwrap().proxy = Some("10.0.0.2:8080".to_string());
        let error = plan.start(8888).unwrap_err();
        assert!(matches!(error, AdbError::ActiveProxy));
        let state = state.lock().unwrap();
        assert!(state.mappings.is_empty());
        assert_eq!(state.proxy.as_deref(), Some("10.0.0.2:8080"));
    }

    #[test]
    fn failed_proxy_write_rolls_back_the_reverse_mapping() {
        let (adb, state) = fake();
        state.lock().unwrap().fail_set_proxy = true;
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let error = plan.start(8888).unwrap_err();
        assert!(matches!(error, AdbError::ProxyPermissionDenied { .. }));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert!(state.mappings.is_empty());
        assert!(state
            .calls
            .iter()
            .any(|call| call.len() == 5 && call[3] == "--remove"));
    }

    #[test]
    fn failed_rollback_is_reported_without_claiming_cleanup() {
        let (adb, state) = fake();
        {
            let mut state = state.lock().unwrap();
            state.fail_set_proxy = true;
            state.fail_remove_reverse = true;
        }
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let error = plan.start(8888).unwrap_err();
        match error {
            AdbError::RollbackFailed { cause, cleanup } => {
                assert!(matches!(*cause, AdbError::ProxyPermissionDenied { .. }));
                assert!(cleanup.contains("remove reverse mapping"));
            }
            other => panic!("unexpected error: {other}"),
        }
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert_eq!(state.mappings.get(&8888), Some(&8888));
    }

    #[test]
    fn failed_reverse_creation_leaves_proxy_untouched() {
        let (adb, state) = fake();
        state.lock().unwrap().fail_add_reverse = true;
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let error = plan.start(8888).unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "add reverse mapping",
                ..
            }
        ));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert!(state.mappings.is_empty());
    }

    #[test]
    fn cleanup_preserves_values_changed_by_the_user() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        let mut session = plan.start(8888).unwrap();
        {
            let mut state = state.lock().unwrap();
            state.proxy = Some("10.0.0.5:9999".to_string());
            state.mappings.insert(9001, 7777);
        }
        session.restore_proxy().unwrap();
        let removal = session.remove_reverse().unwrap();
        assert!(!removal.removed);
        assert!(removal
            .warnings
            .iter()
            .any(|warning| warning.contains("now targets tcp:7777")));
        let calls_after_first_cleanup = {
            let state = state.lock().unwrap();
            assert_eq!(state.proxy.as_deref(), Some("10.0.0.5:9999"));
            assert_eq!(state.mappings.get(&9001), Some(&7777));
            state.calls.len()
        };

        let cleanup = session.cleanup();
        assert!(cleanup.errors.is_empty());
        assert!(cleanup.warnings.is_empty());
        assert_eq!(
            state.lock().unwrap().calls.len(),
            calls_after_first_cleanup,
            "cleanup must not probe again after ownership was resolved"
        );
    }

    #[test]
    fn cleanup_attempts_both_steps_aggregates_failures_and_can_retry() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        let mut session = plan.start(8888).unwrap();
        {
            let mut state = state.lock().unwrap();
            state.fail_clear_proxy = true;
            state.fail_remove_reverse = true;
        }

        let cleanup = session.cleanup();
        assert_eq!(cleanup.errors.len(), 2);
        assert!(matches!(
            cleanup.errors[0],
            AdbError::ProxyPermissionDenied { .. }
        ));
        assert!(cleanup.errors[1]
            .to_string()
            .contains("remove reverse mapping"));
        assert!(cleanup.warnings.is_empty());
        {
            let state = state.lock().unwrap();
            assert_eq!(state.proxy.as_deref(), Some("127.0.0.1:9001"));
            assert_eq!(state.mappings.get(&9001), Some(&8888));
        }

        {
            let mut state = state.lock().unwrap();
            state.fail_clear_proxy = false;
            state.fail_remove_reverse = false;
        }
        let cleanup = session.cleanup();
        assert!(cleanup.errors.is_empty());
        assert!(cleanup
            .warnings
            .iter()
            .any(|warning| warning.contains("cannot atomically compare and remove")));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy, None);
        assert!(state.mappings.is_empty());
    }

    #[test]
    fn cleanup_reports_unreadable_state_without_overwriting() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let mut session = plan.start(8888).unwrap();
        state.lock().unwrap().fail_read_proxy = true;
        let cleanup = session.cleanup();
        // Proxy state cannot be verified, while reverse cleanup still runs.
        assert_eq!(cleanup.errors.len(), 1);
        assert!(cleanup.errors[0].to_string().contains("read proxy"));
        let state = state.lock().unwrap();
        assert_eq!(state.proxy.as_deref(), Some("127.0.0.1:8888"));
        assert!(state.mappings.is_empty());
    }

    #[test]
    fn replacement_after_first_check_is_preserved_and_warned() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        let mut session = plan.start(8888).unwrap();
        // The first --list snapshot still says 9001 -> 8888, but by the time
        // cleanup asks again the mapping belongs to another host endpoint.
        state.lock().unwrap().replace_mapping_after_list = Some((9001, 7777));

        let report = session.remove_reverse().unwrap();
        assert!(!report.removed);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("now targets tcp:7777")));
        let state = state.lock().unwrap();
        assert_eq!(
            state.mappings.get(&9001),
            Some(&7777),
            "a visibly replaced mapping must not be removed"
        );
        assert!(
            !state
                .calls
                .iter()
                .any(|call| call.len() == 5 && call[3] == "--remove"),
            "cleanup must not issue a device-port-only remove after seeing a replacement"
        );
    }

    #[test]
    fn replacement_after_final_check_is_not_silent() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        let mut session = plan.start(8888).unwrap();
        // ADB removes by device port only. Replacing the host endpoint between
        // the last check and --remove is inherently indistinguishable from
        // removing our own mapping; cleanup must still announce that risk.
        state.lock().unwrap().replace_mapping_before_remove = Some((9001, 7777));

        let report = session.remove_reverse().unwrap();
        assert!(report.removed);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("may have been removed")));
        assert_eq!(state.lock().unwrap().mappings.get(&9001), None);
    }

    #[test]
    fn mapping_recreated_after_removal_is_left_in_place_and_warned() {
        let (adb, state) = fake();
        let plan = prepare_usb_capture(&adb, None, Some(9001)).unwrap();
        let mut session = plan.start(8888).unwrap();
        state.lock().unwrap().recreate_mapping_after_remove = Some((9001, 7777));

        let report = session.remove_reverse().unwrap();
        assert!(report.removed);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("appeared during cleanup")));
        let state = state.lock().unwrap();
        assert_eq!(
            state.mappings.get(&9001),
            Some(&7777),
            "a mapping created after removal must be left alone"
        );
        let remove_calls = state
            .calls
            .iter()
            .filter(|call| call.len() == 5 && call[3] == "--remove")
            .count();
        assert_eq!(remove_calls, 1, "cleanup must not remove the new mapping");
    }

    #[test]
    fn invalid_ports_are_rejected_before_adb_is_called() {
        let (adb, state) = fake();
        let error = prepare_usb_capture(&adb, None, Some(0)).unwrap_err();
        assert!(matches!(error, AdbError::InvalidInput(_)));
        assert!(state.lock().unwrap().calls.is_empty());

        let plan = prepare_usb_capture(&adb, None, None).unwrap();
        let calls_before = state.lock().unwrap().calls.len();
        let error = plan.start(0).unwrap_err();
        assert!(matches!(error, AdbError::InvalidInput(_)));
        assert_eq!(state.lock().unwrap().calls.len(), calls_before);
    }
}
