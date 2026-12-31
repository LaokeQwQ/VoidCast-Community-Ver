//! Hard-capped LRU VRAM budget allocator (Redline R5).
//!
//! Enforces a strict user-configurable VRAM budget (e.g. 3.5 GiB on a 4 GB RTX 3050),
//! evicting only unpinned resources whose GPU fence has already completed.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fmt;

/// Unique identifier for a tracked GPU allocation in the VRAM pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResourceId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VramPoolError {
    ZeroSizedAllocation,
    DuplicateResource(ResourceId),
    ResourceNotFound(ResourceId),
    BudgetExceeded {
        requested: u64,
        available: u64,
        budget: u64,
    },
}

impl fmt::Display for VramPoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroSizedAllocation => write!(f, "VRAM allocation size must be > 0"),
            Self::DuplicateResource(id) => write!(f, "VRAM resource {:?} already exists", id),
            Self::ResourceNotFound(id) => write!(f, "VRAM resource {:?} not found", id),
            Self::BudgetExceeded {
                requested,
                available,
                budget,
            } => write!(
                f,
                "VRAM budget exceeded: requested {} bytes, available {} bytes, budget {} bytes",
                requested, available, budget
            ),
        }
    }
}

impl std::error::Error for VramPoolError {}

#[derive(Debug, Clone)]
struct VramEntry {
    size_bytes: u64,
    pinned: bool,
    last_used_tick: u64,
    in_flight_fence: u64,
}

/// Hard-capped LRU VRAM budget pool with GPU fence-aware delayed reclamation.
#[derive(Debug)]
pub struct VramPool {
    budget_bytes: u64,
    used_bytes: u64,
    tick_counter: u64,
    completed_fence: u64,
    entries: HashMap<ResourceId, VramEntry>,
}

impl VramPool {
    /// Creates a new VRAM pool with a hard byte budget.
    pub fn new(budget_bytes: u64) -> Self {
        Self {
            budget_bytes,
            used_bytes: 0,
            tick_counter: 0,
            completed_fence: 0,
            entries: HashMap::new(),
        }
    }

    pub fn budget_bytes(&self) -> u64 {
        self.budget_bytes
    }

    pub fn used_bytes(&self) -> u64 {
        self.used_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn completed_fence(&self) -> u64 {
        self.completed_fence
    }

    /// Advances the completed GPU fence watermark, unlocking older unpinned entries for eviction.
    pub fn advance_completed_fence(&mut self, fence: u64) {
        if fence > self.completed_fence {
            self.completed_fence = fence;
        }
    }

    /// Marks an existing resource as recently used and associates it with the given GPU fence.
    pub fn touch(&mut self, id: ResourceId, in_flight_fence: u64) -> Result<(), VramPoolError> {
        let tick = self.next_tick();
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(VramPoolError::ResourceNotFound(id))?;
        entry.last_used_tick = tick;
        if in_flight_fence > entry.in_flight_fence {
            entry.in_flight_fence = in_flight_fence;
        }
        Ok(())
    }

    /// Updates the pinned status of an existing resource (e.g. active On-Air / LastGoodFrame).
    pub fn set_pinned(&mut self, id: ResourceId, pinned: bool) -> Result<(), VramPoolError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(VramPoolError::ResourceNotFound(id))?;
        entry.pinned = pinned;
        Ok(())
    }

    /// Allocates `size_bytes` for `id`, evicting eligible LRU entries if needed.
    /// Returns the list of evicted `ResourceId`s so the caller can release underlying GPU handles.
    pub fn allocate(
        &mut self,
        id: ResourceId,
        size_bytes: u64,
        pinned: bool,
        in_flight_fence: u64,
    ) -> Result<Vec<ResourceId>, VramPoolError> {
        if size_bytes == 0 {
            return Err(VramPoolError::ZeroSizedAllocation);
        }
        if self.entries.contains_key(&id) {
            return Err(VramPoolError::DuplicateResource(id));
        }

        let evicted = self.evict_for(size_bytes)?;
        let tick = self.next_tick();
        self.entries.insert(
            id,
            VramEntry {
                size_bytes,
                pinned,
                last_used_tick: tick,
                in_flight_fence,
            },
        );
        self.used_bytes += size_bytes;
        Ok(evicted)
    }

    /// Explicitly frees a resource and returns its byte size.
    pub fn free(&mut self, id: ResourceId) -> Result<u64, VramPoolError> {
        let entry = self
            .entries
            .remove(&id)
            .ok_or(VramPoolError::ResourceNotFound(id))?;
        self.used_bytes = self.used_bytes.saturating_sub(entry.size_bytes);
        Ok(entry.size_bytes)
    }

    fn next_tick(&mut self) -> u64 {
        if let Some(next) = self.tick_counter.checked_add(1) {
            self.tick_counter = next;
            return next;
        }
        // Renormalize existing ticks to 1..=len so LRU ordering never wraps or panics.
        let mut ordered: Vec<(ResourceId, u64)> = self
            .entries
            .iter()
            .map(|(&id, e)| (id, e.last_used_tick))
            .collect();
        ordered.sort_by_key(|&(_, t)| t);
        for (idx, (id, _)) in ordered.into_iter().enumerate() {
            if let Some(e) = self.entries.get_mut(&id) {
                e.last_used_tick = (idx as u64) + 1;
            }
        }
        self.tick_counter = (self.entries.len() as u64) + 1;
        self.tick_counter
    }

    fn evict_for(&mut self, needed: u64) -> Result<Vec<ResourceId>, VramPoolError> {
        let available = self.budget_bytes - self.used_bytes;
        if needed <= available {
            return Ok(Vec::new());
        }
        let over_budget = VramPoolError::BudgetExceeded {
            requested: needed,
            available,
            budget: self.budget_bytes,
        };
        if needed > self.budget_bytes {
            return Err(over_budget);
        }

        // Heapify once: reclaiming k victims takes O(n + k log n) instead
        // of scanning the entire cache again after every removal.
        let mut reclaimable = 0u64;
        let mut candidates: BinaryHeap<_> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.pinned && e.in_flight_fence <= self.completed_fence)
            .map(|(id, e)| {
                reclaimable += e.size_bytes;
                Reverse((e.last_used_tick, id.0))
            })
            .collect();
        // Keep the cache intact on failure. Subtraction works even for a
        // u64::MAX budget, where saturating_add would mask the deficit.
        if needed - available > reclaimable {
            return Err(over_budget);
        }
        let mut evicted = Vec::new();
        while self.budget_bytes - self.used_bytes < needed {
            let Reverse((_, id)) = candidates.pop().expect("preflight found enough victims");
            let victim = ResourceId(id);
            let entry = self
                .entries
                .remove(&victim)
                .expect("unique eviction candidate");
            self.used_bytes -= entry.size_bytes;
            evicted.push(victim);
        }
        Ok(evicted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_hard_budget_and_lru_order() {
        let mut pool = VramPool::new(100);
        pool.allocate(ResourceId(1), 40, false, 1).unwrap();
        pool.allocate(ResourceId(2), 40, false, 1).unwrap();
        pool.advance_completed_fence(1);

        // Touch resource 1 so resource 2 becomes the LRU victim.
        pool.touch(ResourceId(1), 1).unwrap();

        let evicted = pool.allocate(ResourceId(3), 50, false, 2).unwrap();
        assert_eq!(evicted, vec![ResourceId(2)]);
        assert_eq!(pool.used_bytes(), 90);
        assert!(pool.used_bytes() <= pool.budget_bytes());
    }

    #[test]
    fn bulk_eviction_preserves_lru_and_fences_at_maximum_budget() {
        let mut pool = VramPool::new(u64::MAX);
        for id in 1..=64 {
            pool.allocate(ResourceId(id), 1, id == 2, 0).unwrap();
        }
        pool.touch(ResourceId(1), 0).unwrap();
        pool.touch(ResourceId(3), 5).unwrap();
        assert!(
            pool.allocate(ResourceId(65), u64::MAX - 1, false, 0)
                .is_err()
        );
        assert_eq!(pool.used_bytes(), 64);
        let evicted = pool
            .allocate(ResourceId(65), u64::MAX - 3, false, 0)
            .unwrap();
        assert_eq!(evicted, (4..=64).map(ResourceId).collect::<Vec<_>>());
        assert_eq!(pool.used_bytes(), u64::MAX);
        assert_eq!(pool.entry_count(), 4);
    }

    #[test]
    fn respects_pinned_and_in_flight_fence_protection() {
        let mut pool = VramPool::new(100);
        // Pinned entry cannot be evicted even if fence completed.
        pool.allocate(ResourceId(1), 50, true, 1).unwrap();
        // Unpinned entry in flight at fence 5 cannot be evicted while completed_fence < 5.
        pool.allocate(ResourceId(2), 40, false, 5).unwrap();
        pool.advance_completed_fence(4);

        let err = pool.allocate(ResourceId(3), 30, false, 5).unwrap_err();
        assert!(matches!(err, VramPoolError::BudgetExceeded { .. }));
        assert_eq!(pool.used_bytes(), 90);

        // Once fence 5 completes, resource 2 becomes eligible for eviction.
        pool.advance_completed_fence(5);
        let evicted = pool.allocate(ResourceId(3), 30, false, 6).unwrap();
        assert_eq!(evicted, vec![ResourceId(2)]);
        assert_eq!(pool.used_bytes(), 80);
    }

    #[test]
    fn doomed_allocation_does_not_evict_cached_resources_and_tick_overflow_preserves_lru() {
        let mut pool = VramPool::new(100);
        pool.allocate(ResourceId(1), 40, false, 1).unwrap();
        pool.allocate(ResourceId(2), 40, false, 1).unwrap();
        pool.advance_completed_fence(1);

        // Request exceeding total budget must fail without wiping ResourceId(1) or ResourceId(2).
        let err = pool.allocate(ResourceId(3), 120, false, 2).unwrap_err();
        assert!(matches!(err, VramPoolError::BudgetExceeded { .. }));
        assert_eq!(pool.entry_count(), 2);
        assert_eq!(pool.used_bytes(), 80);

        // Simulate tick_counter near u64::MAX and verify LRU ordering still works without panic.
        pool.tick_counter = u64::MAX;
        pool.touch(ResourceId(1), 1).unwrap();
        let evicted = pool.allocate(ResourceId(4), 50, false, 2).unwrap();
        assert_eq!(evicted, vec![ResourceId(2)]);
    }
}
