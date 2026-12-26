//! Allocate creation IDs for installed user mappings.
use std::sync::atomic::{AtomicU64, Ordering};

/// An installed mapping between a foreign server and a local principal.
#[derive(Clone, Copy, Debug)]
pub struct UserMapping(u64);

impl UserMapping {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut current = NEXT.load(Ordering::Relaxed);
        loop {
            let next = current
                .checked_add(1)
                .expect("mapping identity counter exhausted");
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(previous) => return Self(previous),
                Err(observed) => current = observed,
            }
        }
    }

    pub(crate) const fn id(self) -> u64 {
        self.0
    }
}
