use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aiproxy_agent_control::{
    descriptor_path, read_descriptor, remove_descriptor, write_descriptor, ControlDescriptor,
    CONTROL_PROTOCOL_VERSION,
};
use interprocess::local_socket::{
    prelude::*,
    tokio::{prelude::*, Listener, Stream},
    ListenerOptions,
};

/// Keep the lock file across exits. Removing its name would allow a second inode to be locked.
pub(crate) struct DesktopOwner {
    _lock: File,
}

impl DesktopOwner {
    pub(crate) fn claim(directory: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(directory)?;
        let mut options = File::options();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(directory.join("desktop-instance.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _lock: file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

pub(crate) struct ControlListener {
    directory: PathBuf,
    descriptor: ControlDescriptor,
    listener: Listener,
    #[cfg(unix)]
    socket_id: (u64, u64),
}

#[cfg(unix)]
fn socket_id(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::other(
            "Unexpected file at the control socket path",
        ));
    }
    Ok((meta.dev(), meta.ino()))
}

fn bind(endpoint: &str) -> Result<Listener, String> {
    #[cfg(unix)]
    let name = endpoint.to_fs_name::<interprocess::local_socket::GenericFilePath>();
    #[cfg(windows)]
    let name = endpoint.to_ns_name::<interprocess::local_socket::GenericNamespaced>();
    let name = name.map_err(|e| format!("Invalid control endpoint: {e}"))?;
    // Cleanup checks ownership explicitly. Dropping a replaced listener must never unlink its successor.
    let options = ListenerOptions::new().name(name).reclaim_name(false);
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::{
            local_socket::ListenerOptionsExt, security_descriptor::SecurityDescriptor,
        };
        let acl = widestring::U16CString::from_str("D:P(A;;GA;;;OW)").map_err(|e| e.to_string())?;
        options
            .security_descriptor(SecurityDescriptor::deserialize(&acl).map_err(|e| e.to_string())?)
    };
    let listener = options
        .create_tokio()
        .map_err(|e| format!("Bind control endpoint: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(endpoint, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Restrict control socket: {e}"))?;
    }
    Ok(listener)
}

impl ControlListener {
    pub(crate) fn open(directory: &Path) -> Result<Self, String> {
        let endpoint = control_endpoint(directory);
        #[cfg(unix)]
        match socket_id(Path::new(&endpoint)) {
            Ok(_) => match std::os::unix::net::UnixStream::connect(&endpoint) {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(&endpoint).map_err(|e| e.to_string())?
                }
                Err(e) => return Err(format!("Probe existing control socket: {e}")),
                Ok(_) => return Err("A desktop control listener already owns this endpoint".into()),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
        let listener = bind(&endpoint)?;
        let channel = Self {
            directory: directory.to_owned(),
            listener,
            #[cfg(unix)]
            socket_id: socket_id(Path::new(&endpoint)).map_err(|e| e.to_string())?,
            descriptor: ControlDescriptor {
                protocol_version: CONTROL_PROTOCOL_VERSION,
                endpoint,
                token: format!(
                    "{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                ),
                pid: std::process::id(),
                app_version: env!("CARGO_PKG_VERSION").into(),
                started_at: chrono::Utc::now().to_rfc3339(),
            },
        };
        write_descriptor(directory, &channel.descriptor)?;
        Ok(channel)
    }

    pub(crate) fn descriptor(&self) -> &ControlDescriptor {
        &self.descriptor
    }

    fn repair(&mut self) -> Result<(), String> {
        #[cfg(unix)]
        {
            let path = Path::new(&self.descriptor.endpoint);
            match socket_id(path) {
                Ok(id) if id == self.socket_id => (),
                Ok(_) => return Err("Another listener owns the control socket path".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.listener = bind(&self.descriptor.endpoint)?;
                    self.socket_id = socket_id(path).map_err(|e| e.to_string())?;
                    tracing::info!(
                        component = "desktop.agent_control",
                        event = "control_socket_restored",
                        "control_socket_restored"
                    );
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        if !descriptor_path(&self.directory)
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            write_descriptor(&self.directory, &self.descriptor)?;
            tracing::info!(
                component = "desktop.agent_control",
                event = "control_descriptor_restored",
                "control_descriptor_restored"
            );
        }
        Ok(())
    }

    pub(crate) async fn serve(
        mut self,
        mut stop: tokio::sync::oneshot::Receiver<()>,
        mut dispatch: impl FnMut(Stream),
    ) {
        let mut check = tokio::time::interval(Duration::from_secs(1));
        let mut last_error = None;
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                _ = check.tick() => match self.repair() {
                    Err(error) if last_error.as_ref() != Some(&error) => {
                        tracing::warn!(component = "desktop.agent_control", event = "control_repair_failed", %error, "control_repair_failed");
                        last_error = Some(error);
                    }
                    Ok(()) => last_error = None,
                    Err(_) => (),
                },
                connection = self.listener.accept() => match connection {
                    Ok(stream) => dispatch(stream),
                    Err(error) => {
                        tracing::error!(component = "desktop.agent_control", event = "control_accept_failed", %error, "control_accept_failed");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        }
    }
}

impl Drop for ControlListener {
    fn drop(&mut self) {
        if read_descriptor(&self.directory).is_ok_and(|d| d == self.descriptor) {
            remove_descriptor(&self.directory);
        }
        #[cfg(unix)]
        if socket_id(Path::new(&self.descriptor.endpoint)).ok() == Some(self.socket_id) {
            let _ = fs::remove_file(&self.descriptor.endpoint);
        }
    }
}

pub(super) fn control_endpoint(data_dir: &Path) -> String {
    #[cfg(unix)]
    {
        data_dir
            .join("agent-control.sock")
            .to_string_lossy()
            .to_string()
    }
    #[cfg(windows)]
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        data_dir.hash(&mut hasher);
        format!("aiproxy-agent-control-{:016x}", hasher.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_desktop_can_own_a_data_directory_until_exit() {
        let directory = tempfile::tempdir().unwrap();
        let owner = DesktopOwner::claim(directory.path()).unwrap().unwrap();
        assert!(DesktopOwner::claim(directory.path()).unwrap().is_none());
        drop(owner);
        assert!(DesktopOwner::claim(directory.path()).unwrap().is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stale_listener_cleanup_preserves_the_current_socket_and_descriptor() {
        let directory = tempfile::tempdir().unwrap();
        let first = ControlListener::open(directory.path()).unwrap();
        let path = PathBuf::from(&first.descriptor.endpoint);
        assert!(ControlListener::open(directory.path()).is_err());
        fs::remove_file(&path).unwrap();
        let replacement = ControlListener::open(directory.path()).unwrap();
        drop(first);
        assert_eq!(socket_id(&path).unwrap(), replacement.socket_id);
        assert!(read_descriptor(directory.path()).unwrap() == replacement.descriptor);
        drop(replacement);
        assert!(!path.exists());
        assert!(!descriptor_path(directory.path()).exists());
    }
}
