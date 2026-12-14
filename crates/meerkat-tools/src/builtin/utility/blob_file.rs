//! Blob file bridge tools.

use super::protected_paths::ProtectedPaths;
use crate::builtin::{BuiltinTool, BuiltinToolError, LeafEntry, ToolOutput};
use async_trait::async_trait;
use base64::Engine;
use meerkat_core::types::{ToolDef, ToolProvenance, ToolSourceKind};
use meerkat_core::{BlobId, BlobStore};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

const MAX_LOAD_FILE_SIZE: u64 = 25 * 1024 * 1024;

const MEDIA_TYPES_BY_EXTENSION: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
    ("txt", "text/plain; charset=utf-8"),
    ("md", "text/markdown; charset=utf-8"),
    ("json", "application/json"),
    ("csv", "text/csv; charset=utf-8"),
    ("pdf", "application/pdf"),
];

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BlobSaveFileArgs {
    /// Blob ID to save.
    blob_id: String,
    /// Destination path, relative to project root or absolute within the project.
    path: String,
    /// Allow replacing an existing file. Defaults to false.
    #[serde(default)]
    overwrite: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BlobLoadFileArgs {
    /// Source file path, relative to project root or absolute within the project.
    path: String,
    /// Optional media type. Inferred from the file extension when omitted.
    #[serde(default)]
    media_type: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BlobInspectArgs {
    /// Blob ID to inspect.
    blob_id: String,
}

#[derive(Clone)]
pub struct BlobSaveFileTool {
    project_root: PathBuf,
    blob_store: Arc<dyn BlobStore>,
    /// The paths this tool never writes: the engine's own directory under
    /// the project root, and what the host declared as its own.
    protected: ProtectedPaths,
}

impl BlobSaveFileTool {
    utility_description!(
        "Save blob bytes from the session blob store to a file inside the project root.",
        "For generated-image requests, first call generate_image, then call this tool with the returned blob id. Does not transcode formats and never returns raw bytes."
    );

    /// The tool rooted at `project_root`. It never writes
    /// `<project_root>/.rkat`.
    pub fn new(project_root: PathBuf, blob_store: Arc<dyn BlobStore>) -> Self {
        Self {
            project_root,
            blob_store,
            protected: ProtectedPaths::default(),
        }
    }

    /// The tool with the host's declared paths protected as well.
    pub(crate) fn protecting(mut self, protected: ProtectedPaths) -> Self {
        self.protected = protected;
        self
    }
}

#[derive(Clone)]
pub struct BlobLoadFileTool {
    project_root: PathBuf,
    blob_store: Arc<dyn BlobStore>,
    /// Where the tool never reads: the engine's own directory and, when
    /// the host declared them, its state and input paths under
    /// `<project_root>/`.
    protected: ProtectedPaths,
}

impl BlobLoadFileTool {
    utility_description!(
        "Read a file from inside the project root and store its bytes in the session blob store.",
        "Returns a blob id that other blob-aware tools can use."
    );

    pub fn new(project_root: PathBuf, blob_store: Arc<dyn BlobStore>) -> Self {
        Self {
            project_root,
            blob_store,
            protected: ProtectedPaths::default(),
        }
    }

    /// The tool with the host's declared paths protected as well.
    pub(crate) fn protecting(mut self, protected: ProtectedPaths) -> Self {
        self.protected = protected;
        self
    }
}

#[derive(Clone)]
pub struct BlobInspectTool {
    blob_store: Arc<dyn BlobStore>,
}

impl BlobInspectTool {
    utility_description!(
        "Inspect a blob in the session blob store without returning raw bytes.",
        "Returns blob id, media type, and decoded byte size."
    );

    pub fn new(blob_store: Arc<dyn BlobStore>) -> Self {
        Self { blob_store }
    }
}

fn resolve_project_path(
    project_root: &Path,
    user_path: &Path,
) -> Result<PathBuf, BuiltinToolError> {
    let mut resolved = if user_path.is_absolute() {
        PathBuf::new()
    } else {
        project_root.to_path_buf()
    };

    for component in user_path.components() {
        match component {
            Component::Prefix(_) => {
                return Err(BuiltinToolError::invalid_args(format!(
                    "unsupported path prefix '{}'",
                    user_path.display()
                )));
            }
            Component::RootDir => resolved = PathBuf::from("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(segment) => resolved.push(segment),
        }
    }

    if !resolved.starts_with(project_root) {
        return Err(BuiltinToolError::invalid_args(format!(
            "path '{}' escapes the project root",
            user_path.display()
        )));
    }

    Ok(resolved)
}

async fn canonical_project_root(project_root: &Path) -> Result<PathBuf, BuiltinToolError> {
    tokio::fs::canonicalize(project_root).await.map_err(|err| {
        BuiltinToolError::execution_failed(format!(
            "cannot resolve project root '{}': {err}",
            project_root.display()
        ))
    })
}

fn ensure_under_root(
    canonical_root: &Path,
    canonical_path: &Path,
    original: &Path,
) -> Result<(), BuiltinToolError> {
    if canonical_path.starts_with(canonical_root) {
        Ok(())
    } else {
        Err(BuiltinToolError::invalid_args(format!(
            "path '{}' escapes the project root (symlink detected)",
            original.display()
        )))
    }
}

async fn ensure_existing_file_under_root(
    project_root: &Path,
    resolved: &Path,
    original: &Path,
) -> Result<std::fs::Metadata, BuiltinToolError> {
    let metadata = tokio::fs::metadata(resolved).await.map_err(|err| {
        BuiltinToolError::execution_failed(format!("cannot read '{}': {err}", resolved.display()))
    })?;
    if !metadata.is_file() {
        return Err(BuiltinToolError::invalid_args(format!(
            "'{}' is not a file",
            original.display()
        )));
    }
    let canonical_root = canonical_project_root(project_root).await?;
    let canonical_path = tokio::fs::canonicalize(resolved).await.map_err(|err| {
        BuiltinToolError::execution_failed(format!(
            "cannot resolve '{}': {err}",
            resolved.display()
        ))
    })?;
    ensure_under_root(&canonical_root, &canonical_path, original)?;
    Ok(metadata)
}

/// Validate and create the parent directories. `entry` runs before the
/// first directory is created, which may be this tool's first change.
async fn ensure_writable_parent_under_root(
    project_root: &Path,
    resolved: &Path,
    original: &Path,
    entry: &mut LeafEntry,
) -> Result<(), BuiltinToolError> {
    let parent = resolved.parent().ok_or_else(|| {
        BuiltinToolError::invalid_args(format!("path '{}' has no parent", original.display()))
    })?;
    let canonical_root = canonical_project_root(project_root).await?;
    let relative_parent = parent.strip_prefix(project_root).map_err(|_| {
        BuiltinToolError::invalid_args(format!(
            "path '{}' escapes the project root",
            original.display()
        ))
    })?;
    let mut current = project_root.to_path_buf();
    for component in relative_parent.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(segment) => current.push(segment),
            _ => {
                return Err(BuiltinToolError::invalid_args(format!(
                    "path '{}' escapes the project root",
                    original.display()
                )));
            }
        }

        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) => {
                let canonical_current = tokio::fs::canonicalize(&current).await.map_err(|err| {
                    BuiltinToolError::execution_failed(format!(
                        "cannot resolve '{}': {err}",
                        current.display()
                    ))
                })?;
                ensure_under_root(&canonical_root, &canonical_current, original)?;
                let target_metadata = if metadata.file_type().is_symlink() {
                    tokio::fs::metadata(&current).await.map_err(|err| {
                        BuiltinToolError::execution_failed(format!(
                            "cannot inspect parent directory '{}': {err}",
                            current.display()
                        ))
                    })?
                } else {
                    metadata
                };
                if !target_metadata.is_dir() {
                    return Err(BuiltinToolError::invalid_args(format!(
                        "'{}' is not a directory",
                        current.display()
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                entry.enter()?;
                tokio::fs::create_dir(&current).await.map_err(|err| {
                    BuiltinToolError::execution_failed(format!(
                        "failed to create parent directory '{}': {err}",
                        current.display()
                    ))
                })?;
                let canonical_current = tokio::fs::canonicalize(&current).await.map_err(|err| {
                    BuiltinToolError::execution_failed(format!(
                        "cannot resolve '{}': {err}",
                        current.display()
                    ))
                })?;
                ensure_under_root(&canonical_root, &canonical_current, original)?;
            }
            Err(err) => {
                return Err(BuiltinToolError::execution_failed(format!(
                    "cannot inspect parent directory '{}': {err}",
                    current.display()
                )));
            }
        }
    }
    Ok(())
}

fn infer_media_type(path: &Path) -> Result<String, BuiltinToolError> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .ok_or_else(|| {
            BuiltinToolError::invalid_args(format!(
                "cannot infer media type for '{}'; provide media_type",
                path.display()
            ))
        })?;
    let extension = extension.to_ascii_lowercase();
    MEDIA_TYPES_BY_EXTENSION
        .iter()
        .find(|(ext, _)| *ext == extension)
        .map(|(_, media_type)| (*media_type).to_string())
        .ok_or_else(|| {
            BuiltinToolError::invalid_args(format!(
                "cannot infer media type from extension '.{extension}'; provide media_type"
            ))
        })
}

fn relative_or_absolute_display(project_root: &Path, path: &Path) -> String {
    path.strip_prefix(project_root)
        .unwrap_or(path)
        .display()
        .to_string()
}

#[async_trait]
impl BuiltinTool for BlobSaveFileTool {
    fn name(&self) -> &'static str {
        "blob_save_file"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: self.name().into(),
            description: Self::DESCRIPTION.into(),
            input_schema: crate::schema::schema_for::<BlobSaveFileArgs>(),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Builtin,
                source_id: "builtin".into(),
                artifact: None,
            }),
        }
    }

    fn default_enabled(&self) -> bool {
        true
    }

    /// Writes a file to disk.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::Mutating
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        self.call_entering(args, LeafEntry::none()).await
    }

    async fn call_with_context(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolOutput, BuiltinToolError> {
        self.call_entering(args, LeafEntry::for_call(context, call)?)
            .await
    }

    fn review_entry_support(&self) -> meerkat_core::approval::review::ReviewEntrySupport {
        meerkat_core::approval::review::ReviewEntrySupport::ConsumesAtEntry
    }
}

impl BlobSaveFileTool {
    /// The entry runs before the first change: a missing parent directory's
    /// creation, or otherwise the destination open.
    async fn call_entering(
        &self,
        args: Value,
        mut entry: LeafEntry,
    ) -> Result<ToolOutput, BuiltinToolError> {
        let args: BlobSaveFileArgs = serde_json::from_value(args)
            .map_err(|err| BuiltinToolError::invalid_args(err.to_string()))?;
        let user_path = PathBuf::from(&args.path);
        let resolved = resolve_project_path(&self.project_root, &user_path)?;
        // Before the blob is read or anything is created: the engine's own
        // directory and the host's declared paths are not the project's to
        // write, and a symbolic link that leads nowhere is not a path to
        // write through (the open would create its target).
        {
            let protected = self.protected.clone();
            let project_root = self.project_root.clone();
            let target = resolved.clone();
            tokio::task::spawn_blocking(move || protected.admit_write(&project_root, &target))
                .await
                .map_err(|err| {
                    BuiltinToolError::execution_failed(format!(
                        "blob_save_file path check failed: {err}"
                    ))
                })?
                .map_err(|refusal| BuiltinToolError::invalid_args(refusal.reason(&user_path)))?;
        }
        let payload = self
            .blob_store
            .get(&BlobId::new(args.blob_id.clone()))
            .await
            .map_err(|err| BuiltinToolError::execution_failed(err.to_string()))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.data.as_bytes())
            .map_err(|err| {
                BuiltinToolError::execution_failed(format!(
                    "blob '{}' payload is not valid base64: {err}",
                    payload.blob_id
                ))
            })?;

        ensure_writable_parent_under_root(&self.project_root, &resolved, &user_path, &mut entry)
            .await?;
        if tokio::fs::try_exists(&resolved).await.map_err(|err| {
            BuiltinToolError::execution_failed(format!(
                "failed to check destination '{}': {err}",
                resolved.display()
            ))
        })? {
            if !args.overwrite {
                return Err(BuiltinToolError::invalid_args(format!(
                    "destination '{}' already exists; set overwrite=true to replace it",
                    user_path.display()
                )));
            }
            ensure_existing_file_under_root(&self.project_root, &resolved, &user_path).await?;
        }

        entry.enter()?;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true);
        if args.overwrite {
            options.create(true).truncate(true);
        } else {
            options.create_new(true);
        }
        let mut file = options.open(&resolved).await.map_err(|err| {
            BuiltinToolError::execution_failed(format!(
                "failed to open destination '{}': {err}",
                resolved.display()
            ))
        })?;
        file.write_all(&bytes).await.map_err(|err| {
            BuiltinToolError::execution_failed(format!(
                "failed to write destination '{}': {err}",
                resolved.display()
            ))
        })?;
        file.flush().await.map_err(|err| {
            BuiltinToolError::execution_failed(format!(
                "failed to flush destination '{}': {err}",
                resolved.display()
            ))
        })?;

        Ok(ToolOutput::Json(json!({
            "blob_id": payload.blob_id,
            "media_type": payload.media_type,
            "path": relative_or_absolute_display(&self.project_root, &resolved),
            "bytes_written": bytes.len(),
        })))
    }
}

#[async_trait]
impl BuiltinTool for BlobLoadFileTool {
    fn name(&self) -> &'static str {
        "blob_load_file"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: self.name().into(),
            description: Self::DESCRIPTION.into(),
            input_schema: crate::schema::schema_for::<BlobLoadFileArgs>(),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Builtin,
                source_id: "builtin".into(),
                artifact: None,
            }),
        }
    }

    fn default_enabled(&self) -> bool {
        true
    }

    /// Writes a blob into the session blob store.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::Mutating
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        self.call_entering(args, LeafEntry::none()).await
    }

    async fn call_with_context(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        args: Value,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolOutput, BuiltinToolError> {
        self.call_entering(args, LeafEntry::for_call(context, call)?)
            .await
    }

    fn review_entry_support(&self) -> meerkat_core::approval::review::ReviewEntrySupport {
        meerkat_core::approval::review::ReviewEntrySupport::ConsumesAtEntry
    }
}

impl BlobLoadFileTool {
    /// The entry runs immediately before the artifact store write, the
    /// tool's first change; reading the source file precedes it.
    async fn call_entering(
        &self,
        args: Value,
        mut entry: LeafEntry,
    ) -> Result<ToolOutput, BuiltinToolError> {
        let args: BlobLoadFileArgs = serde_json::from_value(args)
            .map_err(|err| BuiltinToolError::invalid_args(err.to_string()))?;
        let user_path = PathBuf::from(&args.path);
        let resolved = resolve_project_path(&self.project_root, &user_path)?;
        // Before the file is touched: the engine's own directory and the
        // host's declared paths are not the project's to read.
        self.protected
            .admit_tool_read(&self.project_root, &resolved, &user_path)
            .await?;
        let metadata =
            ensure_existing_file_under_root(&self.project_root, &resolved, &user_path).await?;
        if metadata.len() > MAX_LOAD_FILE_SIZE {
            return Err(BuiltinToolError::invalid_args(format!(
                "file size {} bytes exceeds maximum {} bytes",
                metadata.len(),
                MAX_LOAD_FILE_SIZE
            )));
        }
        let media_type = match args.media_type {
            // Caller-supplied media type is untrusted ingress: parse it
            // fail-closed into the canonical `type/subtype` identity form via
            // the typed owner (`MediaType::parse`) so garbage strings never
            // become stored blob truth or blob-id hash input.
            Some(raw) => meerkat_core::MediaType::parse(&raw)
                .map_err(|err| BuiltinToolError::invalid_args(err.to_string()))?
                .as_str()
                .to_string(),
            None => infer_media_type(&resolved)?,
        };
        let bytes = tokio::fs::read(&resolved).await.map_err(|err| {
            BuiltinToolError::execution_failed(format!(
                "failed to read '{}': {err}",
                resolved.display()
            ))
        })?;
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        entry.enter()?;
        let blob_ref = self
            .blob_store
            .put_artifact(&media_type, &data)
            .await
            .map_err(|err| BuiltinToolError::execution_failed(err.to_string()))?;
        Ok(ToolOutput::Json(json!({
            "blob_id": blob_ref.blob_id,
            "media_type": blob_ref.media_type,
            "path": relative_or_absolute_display(&self.project_root, &resolved),
            "bytes_read": bytes.len(),
        })))
    }
}

#[async_trait]
impl BuiltinTool for BlobInspectTool {
    fn name(&self) -> &'static str {
        "blob_inspect"
    }

    fn def(&self) -> ToolDef {
        ToolDef {
            audience: Default::default(),
            name: self.name().into(),
            description: Self::DESCRIPTION.into(),
            input_schema: crate::schema::schema_for::<BlobInspectArgs>(),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Builtin,
                source_id: "builtin".into(),
                artifact: None,
            }),
        }
    }

    fn default_enabled(&self) -> bool {
        true
    }

    /// Blob-metadata read.
    fn mutation_class(&self) -> meerkat_core::ToolMutationClass {
        meerkat_core::ToolMutationClass::ReadOnly
    }

    async fn call(&self, args: Value) -> Result<ToolOutput, BuiltinToolError> {
        let args: BlobInspectArgs = serde_json::from_value(args)
            .map_err(|err| BuiltinToolError::invalid_args(err.to_string()))?;
        let payload = self
            .blob_store
            .get(&BlobId::new(args.blob_id))
            .await
            .map_err(|err| BuiltinToolError::execution_failed(err.to_string()))?;
        let size_bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.data.as_bytes())
            .map_err(|err| {
                BuiltinToolError::execution_failed(format!(
                    "blob '{}' payload is not valid base64: {err}",
                    payload.blob_id
                ))
            })?
            .len();
        Ok(ToolOutput::Json(json!({
            "blob_id": payload.blob_id,
            "media_type": payload.media_type,
            "size_bytes": size_bytes,
        })))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::{BlobPayload, BlobRef, BlobStoreError};
    use std::collections::HashMap;
    use tokio::sync::Mutex;

    #[derive(Default)]
    struct TestBlobStore {
        blobs: Mutex<HashMap<BlobId, BlobPayload>>,
    }

    #[async_trait]
    impl BlobStore for TestBlobStore {
        async fn put_image(&self, media_type: &str, data: &str) -> Result<BlobRef, BlobStoreError> {
            let blob_id = BlobId::new(format!("sha256:test-{media_type}-{data}"));
            let payload = BlobPayload {
                blob_id: blob_id.clone(),
                media_type: media_type.to_string(),
                data: data.to_string(),
            };
            self.blobs.lock().await.insert(blob_id.clone(), payload);
            Ok(BlobRef {
                blob_id,
                media_type: media_type.to_string(),
            })
        }

        async fn get(&self, blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
            self.blobs
                .lock()
                .await
                .get(blob_id)
                .cloned()
                .ok_or_else(|| BlobStoreError::NotFound(blob_id.clone()))
        }

        async fn delete(&self, blob_id: &BlobId) -> Result<(), BlobStoreError> {
            self.blobs.lock().await.remove(blob_id);
            Ok(())
        }

        fn is_persistent(&self) -> bool {
            false
        }
    }

    fn png_bytes() -> Vec<u8> {
        vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3]
    }

    /// The entry precedes the first change, here the missing parent's mkdir:
    /// a refusal leaves no directory and no file, and keeps its typed error.
    #[tokio::test]
    async fn refused_entry_precedes_the_parent_mkdir_and_the_open() {
        let temp = tempfile::tempdir().unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(temp.path().to_path_buf(), store);
        let refusal = meerkat_core::ToolError::ReviewUnavailable {
            kind: meerkat_core::ReviewUnavailableKind::DeadlineExpired,
        };
        let result = tool
            .call_entering(
                json!({"blob_id": blob_id.as_str(), "path": "fresh/out.png"}),
                LeafEntry::refusing(refusal.clone()),
            )
            .await;
        assert!(
            matches!(&result, Err(BuiltinToolError::EntryRefused(error)) if **error == refusal),
            "expected the typed entry refusal, got {result:?}"
        );
        assert!(
            !temp.path().join("fresh").exists(),
            "no directory was created"
        );
        // With an existing parent the open is the first change.
        let result = tool
            .call_entering(
                json!({"blob_id": blob_id.as_str(), "path": "top.png"}),
                LeafEntry::refusing(refusal),
            )
            .await;
        assert!(matches!(result, Err(BuiltinToolError::EntryRefused(_))));
        assert!(!temp.path().join("top.png").exists(), "no file was opened");
    }

    async fn seeded_store() -> (Arc<dyn BlobStore>, BlobId) {
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let data = base64::engine::general_purpose::STANDARD.encode(png_bytes());
        let blob_ref = store.put_image("image/png", &data).await.unwrap();
        (store, blob_ref.blob_id)
    }

    #[tokio::test]
    async fn save_file_writes_blob_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(temp.path().to_path_buf(), store);
        let output = tool
            .call(json!({
                "blob_id": blob_id.as_str(),
                "path": "out/top-news-infographic.png"
            }))
            .await
            .unwrap()
            .into_json()
            .unwrap();

        let written = tokio::fs::read(temp.path().join("out/top-news-infographic.png"))
            .await
            .unwrap();
        assert_eq!(
            &written[..8],
            &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]
        );
        assert_eq!(output["media_type"], "image/png");
        assert_eq!(output["bytes_written"], png_bytes().len());
    }

    #[tokio::test]
    async fn save_file_rejects_overwrite_by_default() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("out.png"), b"old")
            .await
            .unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(temp.path().to_path_buf(), store);
        let err = tool
            .call(json!({
                "blob_id": blob_id.as_str(),
                "path": "out.png"
            }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already exists"));
    }

    #[tokio::test]
    async fn save_file_allows_explicit_overwrite() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("out.png"), b"old")
            .await
            .unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(temp.path().to_path_buf(), store);
        tool.call(json!({
            "blob_id": blob_id.as_str(),
            "path": "out.png",
            "overwrite": true
        }))
        .await
        .unwrap();
        let written = tokio::fs::read(temp.path().join("out.png")).await.unwrap();
        assert_eq!(written, png_bytes());
    }

    #[tokio::test]
    async fn save_file_rejects_missing_blob() {
        let temp = tempfile::tempdir().unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobSaveFileTool::new(temp.path().to_path_buf(), store);
        let err = tool
            .call(json!({
                "blob_id": "sha256:missing",
                "path": "out.png"
            }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("blob not found"));
    }

    #[tokio::test]
    async fn load_file_stores_blob_with_inferred_media_type() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("source.png"), png_bytes())
            .await
            .unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store.clone());
        let output = tool
            .call(json!({"path": "source.png"}))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(output["media_type"], "image/png");
        let blob_id = BlobId::new(output["blob_id"].as_str().unwrap());
        let payload = store.get(&blob_id).await.unwrap();
        assert_eq!(payload.media_type, "image/png");
    }

    #[tokio::test]
    async fn load_file_accepts_explicit_media_type() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("source.bin"), b"abc")
            .await
            .unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        let output = tool
            .call(json!({"path": "source.bin", "media_type": "application/custom"}))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(output["media_type"], "application/custom");
        assert_eq!(output["bytes_read"], 3);
    }

    #[tokio::test]
    async fn load_file_rejects_malformed_explicit_media_type() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("source.bin"), b"abc")
            .await
            .unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        // Garbage media-type strings must fail closed at the tool boundary
        // instead of becoming stored blob truth / blob-id hash input.
        let err = tool
            .call(json!({"path": "source.bin", "media_type": "not-a-media-type"}))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("not a valid type/subtype"),
            "expected fail-closed MediaType parse error, got: {err}"
        );
    }

    #[tokio::test]
    async fn load_file_canonicalizes_explicit_media_type() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("source.bin"), b"abc")
            .await
            .unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        // Cosmetic variants canonicalize to the single identity form so they
        // never mint divergent blob identities for identical bytes.
        let output = tool
            .call(json!({"path": "source.bin", "media_type": "image/PNG; charset=binary"}))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(output["media_type"], "image/png");
    }

    #[tokio::test]
    async fn load_file_requires_media_type_when_extension_is_unknown() {
        let temp = tempfile::tempdir().unwrap();
        tokio::fs::write(temp.path().join("source.unknown"), b"abc")
            .await
            .unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        let err = tool
            .call(json!({"path": "source.unknown"}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cannot infer media type"));
    }

    #[tokio::test]
    async fn inspect_returns_metadata_without_bytes() {
        let (store, blob_id) = seeded_store().await;
        let tool = BlobInspectTool::new(store);
        let output = tool
            .call(json!({"blob_id": blob_id.as_str()}))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(output["blob_id"], blob_id.as_str());
        assert_eq!(output["media_type"], "image/png");
        assert_eq!(output["size_bytes"], png_bytes().len());
        assert!(output.get("data").is_none());
    }

    #[tokio::test]
    async fn tools_reject_path_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let (store, blob_id) = seeded_store().await;
        let save = BlobSaveFileTool::new(temp.path().to_path_buf(), store.clone());
        let save_err = save
            .call(json!({
                "blob_id": blob_id.as_str(),
                "path": "../escape.png"
            }))
            .await
            .unwrap_err();
        assert!(save_err.to_string().contains("escapes the project root"));

        let load = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        let load_err = load
            .call(json!({"path": "../escape.png"}))
            .await
            .unwrap_err();
        assert!(load_err.to_string().contains("escapes the project root"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tools_reject_symlink_escape() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), temp.path().join("link")).unwrap();
        tokio::fs::write(outside.path().join("source.png"), png_bytes())
            .await
            .unwrap();

        let (store, blob_id) = seeded_store().await;
        let save = BlobSaveFileTool::new(temp.path().to_path_buf(), store.clone());
        let save_err = save
            .call(json!({
                "blob_id": blob_id.as_str(),
                "path": "link/sub/out.png"
            }))
            .await
            .unwrap_err();
        assert!(save_err.to_string().contains("symlink detected"));
        assert!(
            !outside.path().join("sub").exists(),
            "save must reject a symlink escape before creating deeper directories"
        );

        let load = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        let load_err = load
            .call(json!({"path": "link/source.png"}))
            .await
            .unwrap_err();
        assert!(load_err.to_string().contains("symlink detected"));
    }

    #[tokio::test]
    async fn load_file_rejects_oversized_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("large.bin");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_LOAD_FILE_SIZE + 1).unwrap();
        let store: Arc<dyn BlobStore> = Arc::new(TestBlobStore::default());
        let tool = BlobLoadFileTool::new(temp.path().to_path_buf(), store);
        let err = tool
            .call(json!({"path": "large.bin", "media_type": "application/octet-stream"}))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("exceeds maximum"));
    }

    // ---- The engine's own directory, `<project root>/.rkat` ----

    /// The save was refused as a write into the engine's own directory, with
    /// the typed invalid-arguments error and its generic text.
    fn assert_engine_refusal(result: &Result<ToolOutput, BuiltinToolError>, case: &str) {
        assert!(
            matches!(
                result,
                Err(BuiltinToolError::InvalidArgs(reason)) if reason.contains("engine's own directory")
            ),
            "{case}: expected the engine directory refusal, got {result:?}"
        );
    }

    /// `blob_save_file` refuses every path under `.rkat`: one that would
    /// create the directory, every spelling of one, and an overwrite of a
    /// file the engine keeps there.
    #[tokio::test]
    async fn save_file_refuses_the_engine_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(root.clone(), store);

        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": ".rkat/realms/ws-1/runtime.sqlite3"}))
            .await;
        assert_engine_refusal(&result, "a path that would create .rkat");
        assert!(!root.join(".rkat").exists(), "no directory was created");

        tokio::fs::create_dir_all(root.join(".rkat")).await.unwrap();
        tokio::fs::write(root.join(".rkat/config.toml"), b"kept")
            .await
            .unwrap();
        let absolute = root.join(".rkat/absolute.bin");
        for form in [
            ".rkat/plain.bin".to_owned(),
            "./.rkat/dot.bin".to_owned(),
            "out/../.rkat/parent.bin".to_owned(),
            absolute.display().to_string(),
            ".RKAT/upper.bin".to_owned(),
            ".Rkat/mixed.bin".to_owned(),
        ] {
            let result = tool
                .call(json!({"blob_id": blob_id.as_str(), "path": form, "overwrite": true}))
                .await;
            assert_engine_refusal(&result, &form);
        }
        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": ".rkat/config.toml", "overwrite": true}))
            .await;
        assert_engine_refusal(&result, "overwrite of an engine file");
        assert_eq!(
            tokio::fs::read(root.join(".rkat/config.toml"))
                .await
                .unwrap(),
            b"kept"
        );
        let mut entries = tokio::fs::read_dir(root.join(".rkat")).await.unwrap();
        let mut names = Vec::new();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            names.push(entry.file_name());
        }
        assert_eq!(
            names,
            ["config.toml"],
            "nothing else was written under .rkat"
        );
        assert!(!root.join(".RKAT").exists() && !root.join(".Rkat").exists());
    }

    /// A symbolic link inside the project does not open `.rkat` to a save,
    /// and a link whose target does not exist is not written through: the
    /// write would create the target, a path outside the project root
    /// included.
    #[cfg(unix)]
    #[tokio::test]
    async fn save_file_refuses_links_into_the_engine_directory_and_dangling_links() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = outside_dir.path().canonicalize().unwrap();
        tokio::fs::create_dir_all(root.join(".rkat")).await.unwrap();
        tokio::fs::write(root.join(".rkat/config.toml"), b"kept")
            .await
            .unwrap();
        symlink(root.join(".rkat"), root.join("settings")).unwrap();
        symlink(".rkat/config.toml", root.join("alias.toml")).unwrap();
        symlink(outside.join("created.bin"), root.join("outside-link")).unwrap();
        let (store, blob_id) = seeded_store().await;
        let tool = BlobSaveFileTool::new(root.clone(), store);

        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": "settings/planted.bin"}))
            .await;
        assert_engine_refusal(&result, "a directory link into .rkat");
        assert!(!root.join(".rkat/planted.bin").exists());

        // A link into an engine directory deeper in the project: the path
        // names no `.rkat`, the real path does.
        tokio::fs::create_dir_all(root.join("packages/app/.rkat"))
            .await
            .unwrap();
        symlink("packages/app/.rkat", root.join("nested-alias")).unwrap();
        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": "nested-alias/planted.bin"}))
            .await;
        assert_engine_refusal(&result, "a directory link into a nested .rkat");
        assert!(!root.join("packages/app/.rkat/planted.bin").exists());

        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": "alias.toml", "overwrite": true}))
            .await;
        assert_engine_refusal(&result, "a file link into .rkat");
        assert_eq!(
            tokio::fs::read(root.join(".rkat/config.toml"))
                .await
                .unwrap(),
            b"kept"
        );

        for overwrite in [true, false] {
            let result = tool
                .call(json!({"blob_id": blob_id.as_str(), "path": "outside-link", "overwrite": overwrite}))
                .await;
            assert!(
                matches!(
                    &result,
                    Err(BuiltinToolError::InvalidArgs(reason)) if reason.contains("symbolic link")
                ),
                "a dangling link (overwrite={overwrite}): expected the dangling link refusal, got {result:?}"
            );
            assert!(
                !outside.join("created.bin").exists(),
                "the save (overwrite={overwrite}) created a file outside the project root"
            );
        }
    }

    fn assert_engine_read_refusal(result: &Result<ToolOutput, BuiltinToolError>, case: &str) {
        assert!(
            matches!(
                result,
                Err(BuiltinToolError::InvalidArgs(reason))
                    if reason.contains("engine's own directory")
                        && reason.contains("do not read there")
            ),
            "{case}: expected the engine directory read refusal, got {result:?}"
        );
    }

    /// `blob_load_file` does not load a file the engine keeps under `.rkat`
    /// and loads one beside it, and a save beside `.rkat` is still
    /// written. A `.rkat` directory deeper in the project is an engine
    /// directory too (a host started from that subdirectory reads it), so a
    /// save into one is refused.
    #[tokio::test]
    async fn engine_directory_loads_are_refused_and_ordinary_files_are_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        tokio::fs::create_dir_all(root.join(".rkat")).await.unwrap();
        tokio::fs::write(root.join(".rkat/notes.txt"), b"readable")
            .await
            .unwrap();
        tokio::fs::write(root.join("notes.txt"), b"readable")
            .await
            .unwrap();
        let (store, blob_id) = seeded_store().await;
        let load = BlobLoadFileTool::new(root.clone(), Arc::clone(&store));
        let refused = load.call(json!({"path": ".rkat/notes.txt"})).await;
        assert_engine_read_refusal(&refused, ".rkat/notes.txt");
        let loaded = load
            .call(json!({"path": "notes.txt"}))
            .await
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(loaded["bytes_read"], 8);

        let save = BlobSaveFileTool::new(root.clone(), store);
        for path in ["out.png", ".rkat.png", "assets/rkat/out.png"] {
            let saved = save
                .call(json!({"blob_id": blob_id.as_str(), "path": path}))
                .await;
            assert!(saved.is_ok(), "{path}: {saved:?}");
            assert_eq!(tokio::fs::read(root.join(path)).await.unwrap(), png_bytes());
        }
        for path in [
            "assets/.rkat/out.png",
            "packages/app/.rkat/realms/r/runtime.sqlite3",
            "packages/app/.Rkat/mcp.toml",
        ] {
            let result = save
                .call(json!({"blob_id": blob_id.as_str(), "path": path, "overwrite": true}))
                .await;
            assert_engine_refusal(&result, path);
        }
        assert!(!root.join("assets/.rkat").exists() && !root.join("packages").exists());
    }

    /// `blob_load_file` refuses every path under `.rkat`: every spelling of
    /// one, a nested one, one that does not exist, and a symbolic link in
    /// the project that leads into one.
    #[cfg(unix)]
    #[tokio::test]
    async fn load_file_refuses_the_engine_directory_in_every_spelling_and_through_links() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for directory in [".rkat", "packages/app/.rkat", "docs/.Rkat", "out"] {
            tokio::fs::create_dir_all(root.join(directory))
                .await
                .unwrap();
        }
        for file in [
            ".rkat/config.toml",
            "packages/app/.rkat/config.toml",
            "docs/.Rkat/config.toml",
        ] {
            tokio::fs::write(root.join(file), b"kept").await.unwrap();
        }
        symlink(root.join(".rkat"), root.join("settings")).unwrap();
        symlink(".rkat/config.toml", root.join("alias.toml")).unwrap();
        let (store, _) = seeded_store().await;
        let load = BlobLoadFileTool::new(root.clone(), store);

        let absolute = root.join(".rkat/config.toml");
        for path in [
            ".rkat/config.toml",
            "./.rkat/config.toml",
            "out/../.rkat/config.toml",
            absolute.to_str().unwrap(),
            "packages/app/.rkat/config.toml",
            "docs/.Rkat/config.toml",
            ".rkat/absent.toml",
            "settings/config.toml",
            "alias.toml",
        ] {
            // The media type is given, so the call does not stop at the
            // extension: the path alone decides.
            let result = load
                .call(json!({ "path": path, "media_type": "text/plain" }))
                .await;
            assert_engine_read_refusal(&result, path);
        }
    }

    /// `blob_load_file` does not read through a symbolic link whose target
    /// does not exist.
    #[cfg(unix)]
    #[tokio::test]
    async fn load_file_refuses_a_link_that_leads_nowhere() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        symlink(root.join("missing.txt"), root.join("link.txt")).unwrap();
        let (store, _) = seeded_store().await;
        let load = BlobLoadFileTool::new(root.clone(), store);

        let result = load.call(json!({ "path": "link.txt" })).await;
        assert!(
            matches!(
                &result,
                Err(BuiltinToolError::InvalidArgs(reason))
                    if reason.contains("symbolic link whose target does not exist")
                        && reason.ends_with("do not read through it")
            ),
            "expected the dangling link refusal, got {result:?}"
        );
    }

    /// A refused path answers one sentence whatever stands there: a file,
    /// nothing, a file over the size limit, a name with no media type of
    /// its own, or a symbolic link that leads nowhere.
    #[cfg(unix)]
    #[tokio::test]
    async fn load_file_answers_a_refused_path_the_same_whatever_stands_there() {
        use super::super::protected_paths::ReadRefusal;
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for directory in [".rkat", "state"] {
            let directory = root.join(directory);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("notes.txt"), "kept").unwrap();
            std::fs::File::create(directory.join("huge.txt"))
                .unwrap()
                .set_len(MAX_LOAD_FILE_SIZE + 1)
                .unwrap();
            std::fs::write(directory.join("store.sqlite3"), "kept").unwrap();
            symlink(root.join("missing-target"), directory.join("dangling.txt")).unwrap();
        }
        let (store, _) = seeded_store().await;
        let load = BlobLoadFileTool::new(root.clone(), store)
            .protecting(ProtectedPaths::with_host_paths([root.join("state")]));

        for directory in [".rkat", "state"] {
            for name in [
                "notes.txt",
                "absent.txt",
                "huge.txt",
                "store.sqlite3",
                "dangling.txt",
            ] {
                let path = format!("{directory}/{name}");
                let result = load.call(json!({ "path": path })).await;
                assert!(
                    matches!(
                        &result,
                        Err(BuiltinToolError::InvalidArgs(reason))
                            if *reason == ReadRefusal::Protected.reason(Path::new(&path))
                    ),
                    "{path}: expected the one read refusal, got {result:?}"
                );
            }
        }
    }

    /// The paths a host declared as its own are refused like the engine
    /// directory. A host whose tools are rooted inside its own state root
    /// (a server started without a context root) keeps what it declares
    /// there, and a file it did not declare is still written: the state
    /// root contains the project root, so it is not applied as a whole. The
    /// stock hosts declare their realm's documents and stores; this host
    /// declares two documents.
    #[tokio::test]
    async fn save_file_refuses_host_declared_paths() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (store, blob_id) = seeded_store().await;

        // A project with the state root inside it.
        let project = base.join("project");
        tokio::fs::create_dir_all(project.join("state"))
            .await
            .unwrap();
        let tool = BlobSaveFileTool::new(project.clone(), Arc::clone(&store))
            .protecting(ProtectedPaths::with_host_paths([project.join("state")]));
        let result = tool
            .call(json!({"blob_id": blob_id.as_str(), "path": "state/realm/runtime.sqlite3"}))
            .await;
        assert_engine_refusal(&result, "a store under the declared state root");
        assert!(!project.join("state/realm").exists());
        tool.call(json!({"blob_id": blob_id.as_str(), "path": "out.png"}))
            .await
            .unwrap();

        // The realm directory itself as the project root.
        let state_root = base.join("realms");
        let realm = state_root.join("realm-1");
        tokio::fs::create_dir_all(&realm).await.unwrap();
        tokio::fs::write(realm.join("config.toml"), b"kept")
            .await
            .unwrap();
        let tool = BlobSaveFileTool::new(realm.clone(), store).protecting(
            ProtectedPaths::with_host_paths([
                state_root,
                realm.join("config.toml"),
                realm.join("authorization"),
            ]),
        );
        for path in ["config.toml", "authorization/grant-owner.jsonl"] {
            let result = tool
                .call(json!({"blob_id": blob_id.as_str(), "path": path, "overwrite": true}))
                .await;
            assert_engine_refusal(&result, path);
        }
        assert_eq!(
            tokio::fs::read(realm.join("config.toml")).await.unwrap(),
            b"kept"
        );
        assert!(!realm.join("authorization").exists());
        for path in ["out.png", "runtime.sqlite3"] {
            let saved = tool
                .call(json!({"blob_id": blob_id.as_str(), "path": path}))
                .await;
            assert!(saved.is_ok(), "{path}: {saved:?}");
            assert_eq!(
                tokio::fs::read(realm.join(path)).await.unwrap(),
                png_bytes()
            );
        }
    }
}
