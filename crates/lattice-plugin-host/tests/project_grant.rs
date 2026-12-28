//! A `{project}` filesystem grant, as the host computes it: every grant
//! `grant_for` returns carries the editor's project resolver, so a check made
//! with it (a store's, or a multibuffer view's that never reaches one) reads
//! the same projects.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use lattice_core::BufferId;
use lattice_mode::{BufferStore, BufferStoreHandle};
use lattice_plugin_host::capability::TrustTier;
use lattice_plugin_host::host_services::grant_permits_read;
use lattice_plugin_host::{PluginHost, PluginManifest};

struct NoBuffers;

impl BufferStore for NoBuffers {
    fn find_by_name(&self, _name: &str) -> Option<BufferId> {
        None
    }
    fn handle_for(&self, _id: BufferId) -> Option<Arc<dyn lattice_runtime::Document>> {
        None
    }
    fn name_for(&self, _id: BufferId) -> Option<String> {
        None
    }
    fn path_for(&self, _id: BufferId) -> Option<PathBuf> {
        None
    }
    fn insert_document_buffer(
        &self,
        _id: BufferId,
        _kind: lattice_core::BufferKind,
        _handle: Arc<dyn lattice_runtime::Document>,
        _flags: lattice_core::BufferFlags,
        _name: Option<String>,
    ) {
    }
}

fn manifest() -> PluginManifest {
    PluginManifest::from_toml_str(
        "id = \"layout\"\ncapabilities = [\"fs:read:{project}/.lattice/layouts\"]\n",
    )
    .unwrap()
}

#[test]
fn a_computed_grant_reads_the_project_it_is_asked_about() {
    let dirs = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dirs.path()).unwrap();
    let root = base.join("proj");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".lattice/layouts")).unwrap();
    let layout = root.join(".lattice/layouts/work.toml");
    std::fs::write(&layout, "").unwrap();

    let host = PluginHost::with_dirs(base.join("cache"), base.join("data")).unwrap();
    // Before boot wires a resolver, a project grant reaches nothing.
    let unwired = host.grant_for(&manifest(), TrustTier::Bundled).grant;
    assert!(!grant_permits_read(&unwired, &layout));
    assert_eq!(host.current_project_root(), None);

    let resolver: lattice_core::ProjectResolverHandle = Arc::new(
        lattice_core::MarkerResolver::with_default_markers(root.clone()),
    );
    let store = BufferStoreHandle::new(Arc::new(NoBuffers));
    host.set_project_context(resolver, store);

    let grant = host.grant_for(&manifest(), TrustTier::Bundled).grant;
    assert!(grant_permits_read(&grant, &layout));
    assert!(!grant_permits_read(&grant, &root.join(".git")));
    assert_eq!(host.current_project_root(), Some(root));
}
