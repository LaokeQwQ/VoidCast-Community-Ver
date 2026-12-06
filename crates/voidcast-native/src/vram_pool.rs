//! Hard-capped LRU VRAM budget allocator (Redline R5).
//!
//! Enforces a strict user-configurable VRAM budget (e.g. 3.5 GiB on a 4 GB RTX 3050),
//! evicting only unpinned resources whose GPU fence has already completed.

use std::collections::HashMap;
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
        self.tick_counter += 1;
        let tick = self.tick_counter;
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
        self.tick_counter += 1;
        self.entries.insert(
            id,
            VramEntry {
                size_bytes,
                pinned,
                last_used_tick: self.tick_counter,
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
        self.used_bytes -= entry.size_bytes;
        Ok(entry.size_bytes)
    }

    fn evict_for(&mut self, needed: u64) -> Result<Vec<ResourceId>, VramPoolError> {
        let mut evicted = Vec::new();
        while self.used_bytes.saturating_add(needed) > self.budget_bytes {
            let candidate = self
                .entries
                .iter()
                .filter(|(_, e)| !e.pinned && e.in_flight_fence <= self.completed_fence)
                .min_by_key(|(_, e)| e.last_used_tick)
                .map(|(k, _)| *k);

            match candidate {
                Some(victim) => {
                    if let Some(entry) = self.entries.remove(&victim) {
                        self.used_bytes -= entry.size_bytes;
                        evicted.push(victim);
                    }
                }
                None => {
                    return Err(VramPoolError::BudgetExceeded {
                        requested: needed,
                        available: self.budget_bytes.saturating_sub(self.used_bytes),
                        budget: self.budget_bytes,
                    });
                }
            }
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
}
