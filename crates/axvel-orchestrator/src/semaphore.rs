//! Global bounded concurrency semaphore across local and cloud inference pools.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::OrchestratorError;
use crate::model::SlotUtilization;

/// Inference execution pool classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SlotPool {
    /// Local model runtime / GPU / RAM-constrained pool (default concurrency = 1).
    Local,
    /// Remote cloud API pool (default concurrency = 3).
    Cloud,
}

/// Global concurrency gate preventing local OOM/thrashing while permitting parallel cloud branches.
#[derive(Debug, Clone)]
pub struct InferenceSemaphore {
    local_sem: Arc<Semaphore>,
    cloud_sem: Arc<Semaphore>,
    local_max: usize,
    cloud_max: usize,
    local_in_use: Arc<AtomicUsize>,
    cloud_in_use: Arc<AtomicUsize>,
}

/// RAII permit holding a slot in either the local or cloud semaphore pool.
pub struct SlotPermit {
    _permit: OwnedSemaphorePermit,
    counter: Arc<AtomicUsize>,
}

impl Drop for SlotPermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

impl InferenceSemaphore {
    /// Construct a new semaphore with `max_local_slots` (min 1) and `max_cloud_slots` (min 1).
    #[must_use]
    pub fn new(max_local_slots: usize, max_cloud_slots: usize) -> Self {
        let local_max = max_local_slots.max(1);
        let cloud_max = max_cloud_slots.max(1);
        Self {
            local_sem: Arc::new(Semaphore::new(local_max)),
            cloud_sem: Arc::new(Semaphore::new(cloud_max)),
            local_max,
            cloud_max,
            local_in_use: Arc::new(AtomicUsize::new(0)),
            cloud_in_use: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Acquire a concurrency slot for `pool`, aborting immediately if `cancel` is triggered.
    pub async fn acquire(
        &self,
        pool: SlotPool,
        cancel: &CancellationToken,
    ) -> Result<SlotPermit, OrchestratorError> {
        if cancel.is_cancelled() {
            return Err(OrchestratorError::Cancelled);
        }

        let (sem, counter) = match pool {
            SlotPool::Local => (Arc::clone(&self.local_sem), Arc::clone(&self.local_in_use)),
            SlotPool::Cloud => (Arc::clone(&self.cloud_sem), Arc::clone(&self.cloud_in_use)),
        };

        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(OrchestratorError::Cancelled),
            res = sem.acquire_owned() => res.map_err(|_| OrchestratorError::Cancelled)?,
        };

        counter.fetch_add(1, Ordering::SeqCst);
        Ok(SlotPermit {
            _permit: permit,
            counter,
        })
    }

    /// Snapshot current slot utilization for telemetry and HUD rendering.
    #[must_use]
    pub fn utilization(&self) -> SlotUtilization {
        SlotUtilization {
            local_in_use: self.local_in_use.load(Ordering::SeqCst),
            local_max: self.local_max,
            cloud_in_use: self.cloud_in_use.load(Ordering::SeqCst),
            cloud_max: self.cloud_max,
        }
    }
}
