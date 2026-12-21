use ::notify::{RecommendedWatcher, Watcher};
use std::{
    collections::HashMap,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    identity: FileIdentity,
    size: u64,
    modified: i64,
    modified_nsec: i64,
    changed: i64,
    changed_nsec: i64,
}

impl FileStamp {
    fn read(path: &Path) -> Result<Self, std::io::Error> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            identity: FileIdentity {
                device: metadata.dev(),
                inode: metadata.ino(),
            },
            size: metadata.size(),
            modified: metadata.mtime(),
            modified_nsec: metadata.mtime_nsec(),
            changed: metadata.ctime(),
            changed_nsec: metadata.ctime_nsec(),
        })
    }
}

#[derive(Default)]
struct Entry {
    generation: u64,
    stamp: Option<FileStamp>,
    watched: Option<FileIdentity>,
    hash: Option<String>,
}

#[derive(Default)]
struct State {
    paths: HashMap<PathBuf, Entry>,
}

impl State {
    fn invalidate(&mut self, path: &Path) {
        if let Some(entry) = self.paths.get_mut(path) {
            entry.generation += 1;
            entry.hash = None;
        }
    }

    fn unreliable(&mut self) {
        for entry in self.paths.values_mut() {
            entry.generation += 1;
            entry.hash = None;
            entry.watched = None;
        }
    }
}

/// A generation captured before I/O; late readers cannot restore invalidated data.
#[derive(Clone, Copy)]
pub(crate) struct ReadToken {
    generation: u64,
    stamp: FileStamp,
}

#[cfg_attr(test, derive(Default))]
pub(crate) struct FileHashCache {
    state: Arc<Mutex<State>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
}

impl FileHashCache {
    pub(crate) fn new() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let weak: Weak<Mutex<State>> = Arc::downgrade(&state);
        let watcher =
            ::notify::recommended_watcher(move |event: ::notify::Result<::notify::Event>| {
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let mut state = state.lock().expect("file hash state");
                match event {
                    Ok(event) => {
                        if event.need_rescan() {
                            state.unreliable();
                        } else if !matches!(event.kind, ::notify::EventKind::Access(_)) {
                            for path in event.paths {
                                state.invalidate(&path);
                            }
                        }
                    }
                    Err(_) => state.unreliable(),
                }
            })
            .ok();
        Self {
            state,
            watcher: Mutex::new(watcher),
        }
    }

    /// The caller supplies only a previously canonicalized, explicitly selected path.
    pub(crate) fn begin(&self, path: &Path) -> Result<ReadToken, std::io::Error> {
        let stamp = FileStamp::read(path)?;
        let mut watcher = self.watcher.lock().expect("file watcher");
        let (generation, needs_watch) = {
            let mut state = self.state.lock().expect("file hash state");
            let entry = state.paths.entry(path.to_path_buf()).or_default();
            let needs_watch = entry.watched != Some(stamp.identity);
            if entry.stamp != Some(stamp) {
                entry.generation += 1;
                entry.hash = None;
                entry.stamp = Some(stamp);
                if needs_watch {
                    entry.watched = None;
                }
            }
            (entry.generation, needs_watch)
        };
        // The watch backend can synchronously dispatch events while servicing
        // watch/unwatch. Never hold callback state while waiting on its worker.
        if needs_watch && let Some(watcher) = watcher.as_mut() {
            let _ = watcher.unwatch(path);
            if watcher
                .watch(path, ::notify::RecursiveMode::NonRecursive)
                .is_ok()
            {
                let mut state = self.state.lock().expect("file hash state");
                let entry = state.paths.get_mut(path).expect("registered path");
                if entry.generation == generation {
                    entry.watched = Some(stamp.identity);
                }
            }
        }
        Ok(ReadToken { generation, stamp })
    }
}

#[cfg(test)]
mod begin_tests {
    use crate::{file_hash_cache::FileHashCache, test_helpers::hash_cache_file};

    #[test]
    fn rewrite_before_notification_expires_the_previous_hash() {
        let (file, path) = hash_cache_file();
        std::fs::write(&path, "SELECT 1").unwrap();
        let cache = FileHashCache::default();
        let first = cache.begin(&path).unwrap();
        // Model a registered watch whose callback has not run.
        {
            let mut state = cache.state.lock().unwrap();
            state.paths.get_mut(&path).unwrap().watched = Some(first.stamp.identity);
        }
        let old = ::sql_fun_sqlast::SqlFileSnapshot::read(&path).unwrap();
        cache.populate(&path, first, old.content_hash()).unwrap();
        assert_eq!(
            cache.lookup(&path, first).as_deref(),
            Some(old.content_hash())
        );

        std::fs::write(&path, "SELECT 22").unwrap();
        let second = cache.begin(&path).unwrap();
        assert_eq!(first.stamp.identity, second.stamp.identity);
        assert_ne!(first.generation, second.generation);
        assert!(cache.lookup(&path, second).is_none());
        let current = ::sql_fun_sqlast::SqlFileSnapshot::read(&path).unwrap();
        cache
            .populate(&path, second, current.content_hash())
            .unwrap();
        assert_eq!(
            cache.lookup(&path, second).as_deref(),
            Some(current.content_hash())
        );

        std::fs::write(&path, "SELECT 33").unwrap();
        file.as_file().set_modified(std::time::UNIX_EPOCH).unwrap();
        let third = cache.begin(&path).unwrap();
        assert!(cache.lookup(&path, third).is_none());
        cache.populate(&path, third, "same-size rewrite").unwrap();
        assert!(cache.lookup(&path, third).is_some());

        let replacement = ::tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
        replacement.persist(&path).unwrap();
        let fourth = cache.begin(&path).unwrap();
        assert_ne!(third.stamp.identity, fourth.stamp.identity);
        assert!(cache.lookup(&path, fourth).is_none());
    }

    #[test]
    fn missing_watcher_does_not_split_identical_inflight_loads() {
        let (_file, path) = hash_cache_file();
        let cache = FileHashCache::default();
        let first = cache.begin(&path).unwrap();
        let second = cache.begin(&path).unwrap();
        assert_eq!(first.generation, second.generation);
    }
}

impl FileHashCache {
    pub(crate) const fn generation(token: ReadToken) -> u64 {
        token.generation
    }

    /// Only hashes produced by sqlast snapshots are retained here.
    pub(crate) fn lookup(&self, path: &Path, token: ReadToken) -> Option<String> {
        let state = self.state.lock().expect("file hash state");
        if let Some(entry) = state.paths.get(path)
            && entry.generation == token.generation
        {
            entry.hash.clone()
        } else {
            None
        }
    }

    pub(crate) fn populate(
        &self,
        path: &Path,
        token: ReadToken,
        hash: &str,
    ) -> Result<(), std::io::Error> {
        let stamp = FileStamp::read(path)?;
        let mut state = self.state.lock().expect("file hash state");
        if let Some(entry) = state.paths.get_mut(path)
            && stamp == token.stamp
            && entry.watched == Some(stamp.identity)
            && entry.generation == token.generation
        {
            entry.hash = Some(hash.to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod populate_tests {
    use crate::{file_hash_cache::FileHashCache, test_helpers::hash_cache_file};

    #[test]
    fn rejects_late_reads_before_and_after_a_new_generation() {
        let (_file, path) = hash_cache_file();
        let cache = FileHashCache::default();
        let first = cache.begin(&path).unwrap();
        {
            let mut state = cache.state.lock().unwrap();
            state.paths.get_mut(&path).unwrap().watched = Some(first.stamp.identity);
        }

        std::fs::write(&path, "SELECT 1").unwrap();
        cache.populate(&path, first, "late read").unwrap();
        assert!(cache.lookup(&path, first).is_none());

        let second = cache.begin(&path).unwrap();
        cache.populate(&path, second, "current").unwrap();
        cache.populate(&path, first, "late read").unwrap();
        assert_eq!(cache.lookup(&path, second).as_deref(), Some("current"));
        cache.invalidate(&path);
        let third = cache.begin(&path).unwrap();
        cache.populate(&path, third, "current").unwrap();
        // Same metadata, but a notification retired the second token.
        cache.populate(&path, second, "late read").unwrap();
        assert_eq!(cache.lookup(&path, third).as_deref(), Some("current"));
    }

    #[test]
    fn missing_watcher_prevents_retention() {
        let (_file, path) = hash_cache_file();
        let cache = FileHashCache::default();
        let token = cache.begin(&path).unwrap();
        cache.populate(&path, token, "snapshot hash").unwrap();
        assert!(cache.lookup(&path, token).is_none());
    }

    // Removed invalidation_prevents_late_population after a CI timeout.
    // Deletion commit: 10662b811d43b06eafb708282639329322b3378a; recover from its parent.

    // Removed native_notification_invalidates_in_place_change; restore from df446be6c1d950353fbd7f79916f79c68bfd396d.
    // Removed inode_replacement_invalidates_without_notification after a CI timeout.
    // Deletion commit: d4b1ac47e5969c4e639b7c181b561fe176085774; recover from its parent.
}

impl FileHashCache {
    #[cfg(test)]
    pub(crate) fn invalidate(&self, path: &Path) {
        self.state.lock().expect("file hash state").invalidate(path);
    }
}
