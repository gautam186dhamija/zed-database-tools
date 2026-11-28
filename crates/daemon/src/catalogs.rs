//! Cached catalogs, in memory and on disk.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use sha2::{Digest as _, Sha256};
use zed_db_proto::{
    AccessMode, CatalogKey, CatalogReply, CatalogSnapshot, ConnectionSpec, RpcError,
};

use crate::{files, sessions::lock, sessions::rpc_error, tunnels::Tunnels};

/// Keeps a slow load from replacing the result of one that started after it,
/// which has seen at least as much.
#[derive(Default)]
struct Order {
    started: AtomicU64,
    /// For each key, when the load whose result is kept had started.
    kept: Mutex<HashMap<CatalogKey, u64>>,
}

impl Order {
    /// Taken before a load reads anything.
    fn start(&self) -> u64 {
        self.started.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Runs `keep`, one load at a time, unless a later one has been kept.
    fn keep(&self, key: &CatalogKey, started: u64, keep: impl FnOnce()) -> bool {
        let mut kept = lock(&self.kept);
        if kept.get(key).is_some_and(|newer| *newer > started) {
            return false;
        }
        kept.insert(key.clone(), started);
        keep();
        true
    }
}

pub struct Catalogs {
    directory: PathBuf,
    tunnels: Arc<Tunnels>,
    loaded: Mutex<HashMap<CatalogKey, Arc<CatalogSnapshot>>>,
    /// Keys being loaded in the background. `true` means the schema changed
    /// again meanwhile, so the load must be repeated.
    loading: Mutex<HashMap<CatalogKey, bool>>,
    /// Keys loaded since this daemon started; older disk copies may be stale.
    fresh: Mutex<HashSet<CatalogKey>>,
    order: Order,
}

impl Catalogs {
    pub fn new(directory: PathBuf, tunnels: Arc<Tunnels>) -> Self {
        Self {
            directory,
            tunnels,
            loaded: Mutex::default(),
            loading: Mutex::default(),
            fresh: Mutex::default(),
            order: Order::default(),
        }
    }

    pub fn reply(&self, key: &CatalogKey, known_revision: Option<u64>) -> CatalogReply {
        match self.get(key) {
            None => CatalogReply::NotLoaded,
            Some(snapshot) if Some(snapshot.revision) == known_revision => CatalogReply::Unchanged,
            Some(snapshot) => CatalogReply::Snapshot(Box::new((*snapshot).clone())),
        }
    }

    fn get(&self, key: &CatalogKey) -> Option<Arc<CatalogSnapshot>> {
        if let Some(snapshot) = lock(&self.loaded).get(key) {
            return Some(Arc::clone(snapshot));
        }
        // A missing or unreadable cache file only means loading again.
        let bytes = std::fs::read(self.file(key)?).ok()?;
        let (stored_key, snapshot): (CatalogKey, CatalogSnapshot) =
            rmp_serde::from_slice(&bytes).ok()?;
        if stored_key != *key {
            return None;
        }
        let snapshot = Arc::new(snapshot);
        lock(&self.loaded).insert(key.clone(), Arc::clone(&snapshot));
        Some(snapshot)
    }

    fn file(&self, key: &CatalogKey) -> Option<PathBuf> {
        let name: String = Sha256::digest(rmp_serde::to_vec(key).ok()?)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Some(self.directory.join(name))
    }

    /// Connects with a separate read-only session, so no user transaction is
    /// disturbed and uncommitted changes are not picked up.
    pub async fn refresh(&self, spec: &ConnectionSpec) -> Result<u64, RpcError> {
        let key = CatalogKey::from(spec);
        let started = self.order.start();
        let mut session = self.tunnels.connect(spec, AccessMode::ReadOnly).await?;
        let catalog = session.catalog().await.map_err(rpc_error)?;
        let relations = catalog.relations.len() as u64;
        let revision = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
            });
        let snapshot = CatalogSnapshot { revision, catalog };
        let kept = self.order.keep(&key, started, || {
            if let Err(error) = self.store(&key, &snapshot) {
                tracing::warn!("cannot cache the catalog: {error:#}");
            }
            lock(&self.loaded).insert(key.clone(), Arc::new(snapshot));
        });
        lock(&self.fresh).insert(key);
        tracing::info!(source = ?spec.source, relations, kept, "catalog loaded");
        Ok(relations)
    }

    fn store(&self, key: &CatalogKey, snapshot: &CatalogSnapshot) -> anyhow::Result<()> {
        files::create_private_dir(&self.directory)?;
        let path = self
            .file(key)
            .ok_or_else(|| anyhow::anyhow!("cannot name the cache file"))?;
        files::write_private(&path, rmp_serde::to_vec(&(key, snapshot))?)
    }

    /// Loads in the background if this daemon has not yet, or if the schema changed.
    pub fn refresh_later(self: &Arc<Self>, spec: ConnectionSpec, changed: bool) {
        let key = CatalogKey::from(&spec);
        if !changed && lock(&self.fresh).contains(&key) {
            return;
        }
        match lock(&self.loading).entry(key.clone()) {
            Entry::Occupied(mut running) => {
                *running.get_mut() |= changed;
                return;
            }
            Entry::Vacant(entry) => {
                entry.insert(false);
            }
        }
        let catalogs = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                if let Err(error) = catalogs.refresh(&spec).await {
                    tracing::warn!(source = ?spec.source, code = ?error.code, "catalog load failed");
                }
                let mut loading = lock(&catalogs.loading);
                if !loading.get_mut(&key).is_some_and(std::mem::take) {
                    loading.remove(&key);
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_load_cannot_replace_a_newer_one() {
        let order = Order::default();
        let key = CatalogKey {
            host: "h".into(),
            port: 1,
            database: None,
            user: "u".into(),
            via: None,
            oracle: None,
        };
        let other = CatalogKey {
            port: 2,
            ..key.clone()
        };
        let (first, elsewhere, second) = (order.start(), order.start(), order.start());
        assert!(order.keep(&key, second, || {}));
        assert!(!order.keep(&key, first, || panic!("kept the older load")));
        // Another database's loads are separate, and later ones still count.
        assert!(order.keep(&other, elsewhere, || {}));
        assert!(order.keep(&key, order.start(), || {}));
    }
}
