//! Bounded `.proto` source compilation for descriptor-set import.
//!
//! The desktop command compiles user-selected local sources with protox and
//! feeds the resulting FileDescriptorSet through the same validated, SHA-256
//! deduplicated import path as `.pb` / `.protoset` files. Imports may only read
//! regular files below the selected root file's directory; built-in Google
//! well-known imports are supplied by protox.

use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

use protox::prost::Message;
use protox::{
    file::{ChainFileResolver, File, FileResolver, GoogleFileResolver},
    Compiler,
};

use super::*;

pub(super) const MAX_PROTO_SOURCE_FILE_BYTES: usize = 1024 * 1024;
pub(super) const MAX_PROTO_SOURCE_TOTAL_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_PROTO_SOURCE_FILES: usize = 256;

#[derive(Debug, thiserror::Error)]
enum SourceBoundError {
    #[error("Protobuf source '{name}' exceeds the {limit}-byte per-file limit.")]
    FileTooLarge { name: String, limit: usize },
    #[error("Protobuf sources exceed the {limit}-byte total limit.")]
    TotalTooLarge { limit: usize },
    #[error("Protobuf sources exceed the {limit}-file limit.")]
    TooManyFiles { limit: usize },
    #[error("Protobuf import '{name}' must be a relative .proto path inside the selected root directory.")]
    InvalidImportPath { name: String },
    #[error("Protobuf source '{name}' resolves outside the selected root directory.")]
    EscapesRoot { name: String },
    #[error("Protobuf source '{name}' is not a regular file.")]
    NotAFile { name: String },
}

#[derive(Default)]
struct SourceBudget {
    total_bytes: usize,
    path_count: usize,
}

struct BoundedSourceResolver {
    root: PathBuf,
    seen: Mutex<HashSet<String>>,
    budget: Mutex<SourceBudget>,
}

impl BoundedSourceResolver {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            seen: Mutex::new(HashSet::new()),
            budget: Mutex::new(SourceBudget::default()),
        }
    }
}

fn safe_source_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains(':')
        || !name.to_ascii_lowercase().ends_with(".proto")
    {
        return false;
    }
    name.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && !part.chars().any(|character| character.is_control())
    })
}

impl FileResolver for BoundedSourceResolver {
    fn resolve_path(&self, path: &Path) -> Option<String> {
        let relative = if path.is_absolute() {
            let canonical = path.canonicalize().ok()?;
            canonical.strip_prefix(&self.root).ok()?.to_path_buf()
        } else {
            if path.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::RootDir | Component::Prefix(_)
                )
            }) {
                return None;
            }
            path.to_path_buf()
        };
        let name = relative.to_str()?.replace('\\', "/");
        safe_source_name(&name).then_some(name)
    }

    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        if !safe_source_name(name) {
            return Err(protox::Error::new(SourceBoundError::InvalidImportPath {
                name: name.to_string(),
            }));
        }
        let candidate = self.root.join(name);
        let canonical = candidate.canonicalize().map_err(|_| {
            // Keep the resolver contract: missing optional imports let the
            // next chain entry (Google well-known files) answer.
            protox::Error::file_not_found(name)
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(protox::Error::new(SourceBoundError::EscapesRoot {
                name: name.to_string(),
            }));
        }
        let metadata = std::fs::metadata(&canonical).map_err(|error| {
            protox::Error::new(std::io::Error::new(
                error.kind(),
                format!("Unable to inspect Protobuf source '{name}'."),
            ))
        })?;
        if !metadata.is_file() {
            return Err(protox::Error::new(SourceBoundError::NotAFile {
                name: name.to_string(),
            }));
        }
        let size = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
        if size > MAX_PROTO_SOURCE_FILE_BYTES {
            return Err(protox::Error::new(SourceBoundError::FileTooLarge {
                name: name.to_string(),
                limit: MAX_PROTO_SOURCE_FILE_BYTES,
            }));
        }
        let bytes = std::fs::read(&canonical).map_err(|error| {
            protox::Error::new(std::io::Error::new(
                error.kind(),
                format!("Unable to read Protobuf source '{name}'."),
            ))
        })?;
        // Re-check the actual bytes so a file growing between metadata and
        // read cannot bypass per-file or total limits.
        if bytes.len() > MAX_PROTO_SOURCE_FILE_BYTES {
            return Err(protox::Error::new(SourceBoundError::FileTooLarge {
                name: name.to_string(),
                limit: MAX_PROTO_SOURCE_FILE_BYTES,
            }));
        }
        let first_seen = {
            let mut seen = self.seen.lock().unwrap_or_else(|error| error.into_inner());
            seen.insert(name.to_string())
        };
        if first_seen {
            let mut budget = self
                .budget
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if budget.path_count >= MAX_PROTO_SOURCE_FILES {
                return Err(protox::Error::new(SourceBoundError::TooManyFiles {
                    limit: MAX_PROTO_SOURCE_FILES,
                }));
            }
            if budget.total_bytes.saturating_add(bytes.len()) > MAX_PROTO_SOURCE_TOTAL_BYTES {
                return Err(protox::Error::new(SourceBoundError::TotalTooLarge {
                    limit: MAX_PROTO_SOURCE_TOTAL_BYTES,
                }));
            }
            budget.path_count += 1;
            budget.total_bytes = budget.total_bytes.saturating_add(bytes.len());
        }
        let source = String::from_utf8(bytes).map_err(|_| {
            protox::Error::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Protobuf source '{name}' is not valid UTF-8."),
            ))
        })?;
        File::from_source(name, &source)
    }
}

fn map_compile_error(error: protox::Error) -> String {
    let mut message = error.to_string();
    if message.chars().count() > 800 {
        message = message.chars().take(800).collect::<String>() + "...";
    }
    let mut details = serde_json::Map::new();
    if let Some(file) = error.file() {
        details.insert("file".into(), serde_json::json!(file));
    }
    app_error_with_details(
        "PROTOBUF_PROTO_COMPILE_FAILED",
        &format!("Failed to compile Protobuf .proto sources: {message}"),
        details.into(),
    )
}

/// Compile one root `.proto` file, resolving relative imports beneath its
/// canonical directory. Returns the original source file name (used as the
/// stored descriptor display name) and an independent FileDescriptorSet.
fn compile_proto_source_root(path: &Path) -> Result<(String, Vec<u8>), String> {
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("proto"))
    {
        return Err(app_error(
            "PROTOBUF_PROTO_SOURCE_INVALID",
            "Select a .proto source file to compile.",
        ));
    }
    let canonical = path.canonicalize().map_err(|error| {
        app_error(
            "PROTOBUF_PROTO_SOURCE_INVALID",
            format!("Unable to open the selected .proto file: {error}"),
        )
    })?;
    if !canonical.is_file() {
        return Err(app_error(
            "PROTOBUF_PROTO_SOURCE_INVALID",
            "The selected .proto path is not a regular file.",
        ));
    }
    let root = canonical
        .parent()
        .ok_or_else(|| {
            app_error(
                "PROTOBUF_PROTO_SOURCE_INVALID",
                "The selected source has no parent directory.",
            )
        })?
        .to_path_buf();
    let root_name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| safe_source_name(name))
        .ok_or_else(|| {
            app_error(
                "PROTOBUF_PROTO_SOURCE_INVALID",
                "The selected .proto file name is not valid.",
            )
        })?
        .to_string();

    let mut chain = ChainFileResolver::new();
    chain.add(BoundedSourceResolver::new(root));
    chain.add(GoogleFileResolver::new());
    let mut compiler = Compiler::with_file_resolver(chain);
    compiler.include_imports(true).include_source_info(false);
    compiler
        .open_file(root_name.as_str())
        .map_err(map_compile_error)?;
    let bytes = compiler.file_descriptor_set().encode_to_vec();
    if bytes.len() > MAX_DESCRIPTOR_IMPORT_BYTES {
        return Err(app_error(
            "PROTOBUF_DESCRIPTOR_TOO_LARGE",
            format!(
                "Compiled descriptor set is {} bytes; the limit is {} bytes.",
                bytes.len(),
                MAX_DESCRIPTOR_IMPORT_BYTES
            ),
        ));
    }
    // Validate before touching storage so malformed output never gets stored.
    ParsedDescriptorSet::parse(&bytes).map_err(protobuf_error_to_app_error)?;
    Ok((root_name, bytes))
}

#[tauri::command]
pub async fn import_protobuf_proto_file(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<ImportProtobufDescriptorSetResult>, String> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Protobuf source", &["proto"])
        .set_title("Import Protobuf .proto source")
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|error| app_error(ERR_INTERNAL, format!("dialog channel closed: {error}")))?
    else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|_| {
        app_error(
            ERR_INVALID_INPUT,
            "The selected .proto source is not a local file.",
        )
    })?;
    let state = Arc::clone(state.inner());
    let result = run_blocking_command("import_protobuf_proto_file", move || {
        let (file_name, bytes) = compile_proto_source_root(&path)?;
        import_protobuf_descriptor_bytes_impl(state.as_ref(), &file_name, &bytes)
    })
    .await?;
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, source: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, source).unwrap();
    }

    fn compile_err(path: &Path) -> serde_json::Value {
        serde_json::from_str(&compile_proto_source_root(path).unwrap_err()).unwrap()
    }

    #[test]
    fn compiles_nested_imports_and_google_well_known_types() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &dir.path().join("common/types.proto"),
            r#"syntax = "proto3";
package demo;
message Item { string name = 1; int64 id = 2; }
"#,
        );
        write(
            &dir.path().join("service.proto"),
            r#"syntax = "proto3";
package demo;
import "common/types.proto";
import "google/protobuf/timestamp.proto";
message Echo { Item item = 1; google.protobuf.Timestamp at = 2; }
service EchoService {
  rpc Unary(Echo) returns (Echo);
  rpc Stream(stream Echo) returns (stream Echo);
}
"#,
        );
        let (name, bytes) = compile_proto_source_root(&dir.path().join("service.proto")).unwrap();
        assert_eq!(name, "service.proto");
        let parsed = ParsedDescriptorSet::parse(&bytes).unwrap();
        let unary = parsed.method_for_path("/demo.EchoService/Unary").unwrap();
        assert_eq!(unary.input_type, "demo.Echo");
        assert!(!unary.client_streaming);
        let stream = parsed.method_for_path("/demo.EchoService/Stream").unwrap();
        assert!(stream.client_streaming && stream.server_streaming);
        assert!(parsed
            .summary()
            .file_names
            .iter()
            .any(|name| name == "google/protobuf/timestamp.proto"));
        assert!(parsed
            .summary()
            .file_names
            .iter()
            .any(|name| name == "common/types.proto"));
        let (_, again) = compile_proto_source_root(&dir.path().join("service.proto")).unwrap();
        assert_eq!(
            bytes, again,
            "compiled descriptor sets must dedupe by content"
        );
    }

    #[test]
    fn returns_structured_compile_errors_without_storing_partial_output() {
        let dir = tempfile::tempdir().unwrap();
        let syntax = dir.path().join("broken.proto");
        write(
            &syntax,
            "syntax = \"proto3\"; message Broken { string x = ; }",
        );
        assert_eq!(
            compile_err(&syntax)["code"],
            "PROTOBUF_PROTO_COMPILE_FAILED"
        );

        let missing = dir.path().join("missing.proto");
        write(
            &missing,
            "syntax = \"proto3\"; import \"not/there.proto\"; message M {}",
        );
        assert_eq!(
            compile_err(&missing)["code"],
            "PROTOBUF_PROTO_COMPILE_FAILED"
        );

        let bad_ext = dir.path().join("wrong.txt");
        write(&bad_ext, "syntax = \"proto3\";");
        assert_eq!(
            compile_err(&bad_ext)["code"],
            "PROTOBUF_PROTO_SOURCE_INVALID"
        );
    }

    #[test]
    fn rejects_imports_that_escape_the_root_directory() {
        let parent = tempfile::tempdir().unwrap();
        write(
            &parent.path().join("secret.proto"),
            "syntax = \"proto3\"; package secret; message Hidden { string token = 1; }",
        );
        let root = parent.path().join("root");
        let entry = root.join("entry.proto");
        write(
            &entry,
            "syntax = \"proto3\"; import \"../secret.proto\"; message M {}",
        );
        let error = compile_err(&entry);
        assert_eq!(error["code"], "PROTOBUF_PROTO_COMPILE_FAILED");
        assert!(error["message"]
            .as_str()
            .unwrap()
            .contains("Failed to compile"));
        // protox-parse rejects parent-directory import tokens before resolving;
        // the resolver guard below still protects direct/normalized traversal.
        let resolver = BoundedSourceResolver::new(root.canonicalize().unwrap());
        let direct = resolver.open_file("../secret.proto").unwrap_err();
        assert!(direct.to_string().contains("root directory"));
        let absolute = resolver
            .open_file(&parent.path().join("secret.proto").to_string_lossy())
            .unwrap_err();
        assert!(absolute.to_string().contains("root directory"));
    }

    #[test]
    fn enforces_per_file_and_total_source_limits_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let large = dir.path().join("large.proto");
        write(
            &large,
            &format!(
                "syntax = \"proto3\";\n//{}\nmessage M {{}}",
                "x".repeat(MAX_PROTO_SOURCE_FILE_BYTES)
            ),
        );
        let error = compile_err(&large);
        assert_eq!(error["code"], "PROTOBUF_PROTO_COMPILE_FAILED");
        assert!(error["message"]
            .as_str()
            .unwrap()
            .contains("per-file limit"));

        let resolver = BoundedSourceResolver::new(dir.path().canonicalize().unwrap());
        for index in 0..9 {
            let name = format!("part{index}.proto");
            write(
                &dir.path().join(&name),
                &format!("//{}", "y".repeat(MAX_PROTO_SOURCE_FILE_BYTES - 100)),
            );
        }
        for index in 0..8 {
            resolver.open_file(&format!("part{index}.proto")).unwrap();
        }
        let error = resolver.open_file("part8.proto").unwrap_err();
        assert!(error.to_string().contains("total limit"));
    }
}
