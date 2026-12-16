//! The file system of the `tsc -b` host, whose lookups the parse workers of
//! each program load read too. wasm has no parse workers, so there the host
//! has the plain `CachedFs` (host.rs).

use crate::frontend::prelude::*;
use std::sync::Arc;
use std::time::SystemTime;

// Go: vfs/cachedvfs/cachedvfs.go FS, the file system of the build host
// (`cachedvfs.From(sys.FS())`, orchestrator.go:996).
// PORT: the same cache as `CachedFs` (always enabled: the build host
// never disables it), but the `FileExists`, `DirectoryExists`,
// `Realpath` and `GetAccessibleEntries` lookups live in a
// `BuildStatCache` that the parse workers of each program load read too
// (`CompilerHost::stat_cache`), as Go parse tasks share the host's
// cachedvfs. This cache lasts for the whole build, and a write does not
// update it (cachedvfs.go:145), so a later program can find a lookup here
// that an earlier program made before the build wrote that path. It holds
// only the lookups that Go makes: the workers' own lookups stay out of it
// unless the loader uses them (see `BuildStatCache`).
pub struct BuildCachedFs {
    fs: Rc<dyn Fs>,
    pub stats: Arc<BuildStatCache>,
    stat_cache: RefCell<FxHashMap<String, Option<FileInfo>>>,
}

// Go: cachedvfs.go:25 From
pub fn cachedvfs_from(fs: Rc<dyn Fs>) -> Rc<BuildCachedFs> {
    Rc::new(BuildCachedFs {
        fs,
        stats: Arc::default(),
        stat_cache: RefCell::default(),
    })
}

impl BuildCachedFs {
    // Go: cachedvfs.go:41 ClearCache
    pub fn clear_cache(&self) {
        self.stats.clear();
        self.stat_cache.borrow_mut().clear();
    }
}

impl Fs for BuildCachedFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.fs.use_case_sensitive_file_names()
    }

    fn file_exists(&self, path: &str) -> bool {
        self.stats.file_exists(path, || self.fs.file_exists(path))
    }

    fn read_file(&self, path: &str) -> (String, bool) {
        self.fs.read_file(path)
    }

    fn write_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.write_file(path, data)
    }

    fn append_file(&self, path: &str, data: &str) -> Result<(), FsError> {
        self.fs.append_file(path, data)
    }

    fn remove(&self, path: &str) -> Result<(), FsError> {
        self.fs.remove(path)
    }

    fn chtimes(
        &self,
        path: &str,
        a_time: Option<SystemTime>,
        m_time: Option<SystemTime>,
    ) -> Result<(), FsError> {
        self.fs.chtimes(path, a_time, m_time)
    }

    fn directory_exists(&self, path: &str) -> bool {
        self.stats
            .directory_exists(path, || self.fs.directory_exists(path))
    }

    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.stats
            .entries(path, || self.fs.get_accessible_entries(path))
    }

    fn stat(&self, path: &str) -> Option<FileInfo> {
        if let Some(ret) = self.stat_cache.borrow().get(path) {
            return ret.clone();
        }
        let ret = self.fs.stat(path);
        self.stat_cache
            .borrow_mut()
            .insert(path.to_string(), ret.clone());
        ret
    }

    fn realpath(&self, path: &str) -> String {
        self.stats.realpath(path, || self.fs.realpath(path))
    }
}
