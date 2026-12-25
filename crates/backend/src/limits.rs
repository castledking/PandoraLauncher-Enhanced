//! How much the launcher downloads and writes at once, as set in the settings. A new limit counts
//! for whatever starts after it was set.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use schema::backend_config::ResourceLimits;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

static DOWNLOADS: Lazy<AtomicUsize> = Lazy::new(|| AtomicUsize::new(ResourceLimits::default().downloads()));
static WRITES: Lazy<AtomicUsize> = Lazy::new(|| AtomicUsize::new(ResourceLimits::default().writes()));

/// Shared by everything that installs content, however many installs are going on.
static CONTENT_INSTALLS: Lazy<RwLock<Arc<Semaphore>>> = Lazy::new(|| RwLock::new(Arc::new(downloads())));

pub fn apply(limits: &ResourceLimits) {
    WRITES.store(limits.writes(), Ordering::Relaxed);
    let previous = DOWNLOADS.swap(limits.downloads(), Ordering::Relaxed);
    if previous != limits.downloads() {
        *CONTENT_INSTALLS.write() = Arc::new(downloads());
    }
}

/// For one batch of downloads.
pub fn downloads() -> Semaphore {
    Semaphore::new(DOWNLOADS.load(Ordering::Relaxed))
}

/// For one batch of files to check and write.
pub fn writes() -> Semaphore {
    Semaphore::new(WRITES.load(Ordering::Relaxed))
}

pub async fn content_install() -> OwnedSemaphorePermit {
    let semaphore = CONTENT_INSTALLS.read().clone();
    semaphore.acquire_owned().await.expect("never closed")
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test, since the limits are the same for the whole process
    #[tokio::test]
    async fn a_new_limit_counts_from_then_on() {
        let held = content_install().await;

        apply(&ResourceLimits {
            concurrent_downloads: 1,
            concurrent_writes: 3,
            keep_unused_gib: None,
        });
        assert_eq!(downloads().available_permits(), 1);
        assert_eq!(writes().available_permits(), 3);

        // What was started under the old limit doesn't hold up what comes after
        let first = content_install().await;
        assert!(CONTENT_INSTALLS.read().try_acquire().is_err());
        drop((held, first));
        assert!(CONTENT_INSTALLS.read().try_acquire().is_ok());

        apply(&ResourceLimits::default());
        assert_eq!(downloads().available_permits(), 8);
        assert_eq!(writes().available_permits(), 32);
    }
}
