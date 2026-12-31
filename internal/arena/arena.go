package arena

import (
	"errors"
	"math"
	"sync"
	"sync/atomic"
	"unsafe"
)

const (
	// PageAlignment is 64 KiB, matching Windows VirtualAlloc granularity and GPU staging alignment.
	PageAlignment uintptr = 64 * 1024
	// MaxSlots caps the fixed-size noscan slot metadata table inside SlabArena.
	MaxSlots = 256
	// InvalidSlot represents an unassigned or failed slot allocation.
	InvalidSlot SlotID = ^uint32(0)
)

const (
	slotFree uint32 = iota
	slotClaiming
	slotActive
	slotPendingFence
)

const maxInt = int(^uint(0) >> 1)

var (
	ErrInvalidConfig  = errors.New("arena: invalid slot count or slot size")
	ErrArenaClosed    = errors.New("arena: slab arena is closed")
	ErrArenaFull      = errors.New("arena: no free off-heap slots available")
	ErrInvalidSlot    = errors.New("arena: invalid slot id")
	ErrSlotNotActive  = errors.New("arena: slot is not active")
)

// SlotID identifies an off-heap 64KiB-aligned slab slot without Go heap pointers.
type SlotID = uint32

// SlotMeta is a pointer-free (noscan) metadata descriptor for a single off-heap slot.
type SlotMeta struct {
	offset   uint64
	capacity uint64
	refCount atomic.Int32
	state    atomic.Uint32
	fenceID  atomic.Uint64
}

// SlabArena manages a contiguous 64KiB-aligned off-heap OS memory block divided into fixed slots.
// All fields are pointer-free (noscan) and zero runtime.SetFinalizer calls are ever used.
type SlabArena struct {
	opMu           sync.RWMutex
	rawAddr        uintptr
	baseAddr       uintptr
	rawSize        uintptr
	slotSize       uint64
	slotCount      uint32
	closed         atomic.Bool
	nextCursor     atomic.Uint32
	completedFence atomic.Uint64
	slots          [MaxSlots]SlotMeta
}

// NewSlabArena allocates an OS-backed off-heap slab with slotCount slots of at least minSlotBytes,
// each aligned to 64 KiB. Call Close() explicitly when finished.
func NewSlabArena(slotCount uint32, minSlotBytes uint64) (*SlabArena, error) {
	if slotCount == 0 || slotCount > MaxSlots || minSlotBytes == 0 {
		return nil, ErrInvalidConfig
	}
	if minSlotBytes > uint64(maxInt)-uint64(PageAlignment) {
		return nil, ErrInvalidConfig
	}
	alignedSlot := alignUp64(minSlotBytes, uint64(PageAlignment))
	if alignedSlot == 0 || alignedSlot > uint64(maxInt) {
		return nil, ErrInvalidConfig
	}
	if uint64(slotCount) > (uint64(maxInt)-uint64(PageAlignment))/alignedSlot {
		return nil, ErrInvalidConfig
	}
	totalBytes := uintptr(uint64(slotCount) * alignedSlot)
	raw, base, rawSz, err := allocOSMemory(totalBytes)
	if err != nil {
		return nil, err
	}

	a := &SlabArena{
		rawAddr:   raw,
		baseAddr:  base,
		rawSize:   rawSz,
		slotSize:  alignedSlot,
		slotCount: slotCount,
	}
	for i := uint32(0); i < slotCount; i++ {
		a.slots[i].offset = uint64(i) * alignedSlot
		a.slots[i].capacity = alignedSlot
		a.slots[i].state.Store(slotFree)
	}
	return a, nil
}

// Close releases the underlying OS memory slab immediately.
func (a *SlabArena) Close() error {
	if a == nil {
		return nil
	}
	a.opMu.Lock()
	defer a.opMu.Unlock()
	if !a.closed.CompareAndSwap(false, true) {
		return nil
	}
	err := freeOSMemory(a.rawAddr, a.rawSize)
	a.rawAddr = 0
	a.baseAddr = 0
	a.rawSize = 0
	return err
}

// BaseAddress returns the 64KiB-aligned base virtual address of the off-heap slab.
func (a *SlabArena) BaseAddress() uintptr {
	if a == nil {
		return 0
	}
	a.opMu.RLock()
	addr := a.baseAddr
	a.opMu.RUnlock()
	return addr
}

// SlotSize returns the aligned byte capacity of each slot.
func (a *SlabArena) SlotSize() uint64 {
	if a == nil {
		return 0
	}
	return a.slotSize
}

// SlotCount returns the configured number of slots.
func (a *SlabArena) SlotCount() uint32 {
	if a == nil {
		return 0
	}
	return a.slotCount
}

// Acquire claims a free slot with initial refcount 1 in O(slotCount) without heap allocations.
func (a *SlabArena) Acquire() (SlotID, error) {
	if a == nil {
		return InvalidSlot, ErrArenaClosed
	}
	a.opMu.RLock()
	if a.closed.Load() {
		a.opMu.RUnlock()
		return InvalidSlot, ErrArenaClosed
	}
	n := a.slotCount
	if n == 0 {
		a.opMu.RUnlock()
		return InvalidSlot, ErrArenaFull
	}
	// Wrap in slot space, not uint32 space: n need not divide 2^32.
	idx := (a.nextCursor.Add(1) - 1) % n
	for i := uint32(0); i < n; i++ {
		m := &a.slots[idx]
		if m.state.CompareAndSwap(slotFree, slotClaiming) {
			m.fenceID.Store(0)
			m.refCount.Store(1)
			m.state.Store(slotActive)
			a.opMu.RUnlock()
			return idx, nil
		}
		idx++
		if idx == n {
			idx = 0
		}
	}
	a.opMu.RUnlock()
	return InvalidSlot, ErrArenaFull
}

// Retain increments the atomic reference count of an active slot.
func (a *SlabArena) Retain(id SlotID) error {
	if a == nil {
		return ErrArenaClosed
	}
	a.opMu.RLock()
	m, err := a.slot(id)
	if err != nil {
		a.opMu.RUnlock()
		return err
	}
	for {
		if m.state.Load() != slotActive {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		cur := m.refCount.Load()
		if cur <= 0 || cur == math.MaxInt32 {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		if m.refCount.CompareAndSwap(cur, cur+1) {
			a.opMu.RUnlock()
			return nil
		}
	}
}

// Release decrements the atomic reference count of a slot. When the last reference drops:
// - if no fence is attached, the slot immediately returns to slotFree;
// - if a fence was previously attached via ReleaseAfterFence, it waits in slotPendingFence
//   unless that fence has already completed.
func (a *SlabArena) Release(id SlotID) error {
	if a == nil {
		return ErrArenaClosed
	}
	a.opMu.RLock()
	m, err := a.slot(id)
	if err != nil {
		a.opMu.RUnlock()
		return err
	}
	for {
		if m.state.Load() != slotActive {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		cur := m.refCount.Load()
		if cur <= 0 {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		if m.refCount.CompareAndSwap(cur, cur-1) {
			if cur == 1 {
				a.finalizeZeroRef(m)
			}
			a.opMu.RUnlock()
			return nil
		}
	}
}

func attachMaxFence(dst *atomic.Uint64, fenceID uint64) {
	for {
		cur := dst.Load()
		if fenceID <= cur || dst.CompareAndSwap(cur, fenceID) {
			return
		}
	}
}

// ReleaseAfterFence attaches a GPU fence ID to the slot and releases one reference.
// The slot is not eligible for reuse until CompleteFence(fenceID) marks the fence complete.
func (a *SlabArena) ReleaseAfterFence(id SlotID, fenceID uint64) error {
	if a == nil {
		return ErrArenaClosed
	}
	a.opMu.RLock()
	m, err := a.slot(id)
	if err != nil {
		a.opMu.RUnlock()
		return err
	}
	for {
		if m.state.Load() != slotActive {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		cur := m.refCount.Load()
		if cur <= 0 {
			a.opMu.RUnlock()
			return ErrSlotNotActive
		}
		if cur > 1 {
			attachMaxFence(&m.fenceID, fenceID)
		}
		if m.refCount.CompareAndSwap(cur, cur-1) {
			if cur == 1 {
				attachMaxFence(&m.fenceID, fenceID)
				a.finalizeZeroRef(m)
			}
			a.opMu.RUnlock()
			return nil
		}
	}
}

func (a *SlabArena) finalizeZeroRef(m *SlotMeta) {
	fid := m.fenceID.Load()
	if fid == 0 || fid <= a.completedFence.Load() {
		m.fenceID.Store(0)
		m.state.Store(slotFree)
		return
	}
	m.state.Store(slotPendingFence)
	// Re-check completedFence after storing slotPendingFence to avoid missing concurrent CompleteFence.
	a.reclaimCompleted(m)
}

// A delayed completer can observe a different pending generation of the same
// slot. Claim it first, recheck the fence, then publish free as the last write.
func (a *SlabArena) reclaimCompleted(m *SlotMeta) bool {
	for m.state.Load() == slotPendingFence && m.fenceID.Load() <= a.completedFence.Load() {
		if !m.state.CompareAndSwap(slotPendingFence, slotClaiming) {
			return false
		}
		if m.fenceID.Load() <= a.completedFence.Load() {
			m.fenceID.Store(0)
			m.state.Store(slotFree)
			return true
		}
		// The slot was recycled; re-arm it and check for a racing completion.
		m.state.Store(slotPendingFence)
	}
	return false
}

// CompleteFence advances the monotonic GPU fence watermark and reclaims all pending slots
// whose fenceID <= fenceID. Returns the number of reclaimed slots.
func (a *SlabArena) CompleteFence(fenceID uint64) int {
	if a == nil {
		return 0
	}
	a.opMu.RLock()
	if a.closed.Load() {
		a.opMu.RUnlock()
		return 0
	}
	attachMaxFence(&a.completedFence, fenceID)
	reclaimed := 0
	for i := uint32(0); i < a.slotCount; i++ {
		if a.reclaimCompleted(&a.slots[i]) {
			reclaimed++
		}
	}
	a.opMu.RUnlock()
	return reclaimed
}

// SlotAddr returns the 64KiB-aligned off-heap virtual address for slot id.
func (a *SlabArena) SlotAddr(id SlotID) (uintptr, error) {
	if a == nil {
		return 0, ErrArenaClosed
	}
	a.opMu.RLock()
	m, err := a.slot(id)
	if err != nil {
		a.opMu.RUnlock()
		return 0, err
	}
	addr := a.baseAddr + uintptr(m.offset)
	a.opMu.RUnlock()
	return addr, nil
}

// Bytes returns a zero-copy byte slice backed directly by the off-heap OS slab for slot id.
func (a *SlabArena) Bytes(id SlotID) ([]byte, error) {
	addr, err := a.SlotAddr(id)
	if err != nil {
		return nil, err
	}
	basePtr := *(*unsafe.Pointer)(unsafe.Pointer(&addr))
	return unsafe.Slice((*byte)(basePtr), int(a.slotSize)), nil
}

// RefCount returns the current atomic reference count for diagnostics/testing.
func (a *SlabArena) RefCount(id SlotID) (int32, error) {
	if a == nil {
		return 0, ErrArenaClosed
	}
	a.opMu.RLock()
	m, err := a.slot(id)
	if err != nil {
		a.opMu.RUnlock()
		return 0, err
	}
	rc := m.refCount.Load()
	a.opMu.RUnlock()
	return rc, nil
}

// ActiveCount returns the number of currently active (non-free) slots.
func (a *SlabArena) ActiveCount() uint32 {
	if a == nil {
		return 0
	}
	a.opMu.RLock()
	if a.closed.Load() {
		a.opMu.RUnlock()
		return 0
	}
	var count uint32
	for i := uint32(0); i < a.slotCount; i++ {
		if a.slots[i].state.Load() != slotFree {
			count++
		}
	}
	a.opMu.RUnlock()
	return count
}

func (a *SlabArena) slot(id SlotID) (*SlotMeta, error) {
	if a == nil || a.closed.Load() {
		return nil, ErrArenaClosed
	}
	if id >= a.slotCount {
		return nil, ErrInvalidSlot
	}
	return &a.slots[id], nil
}

func alignUp64(v, align uint64) uint64 {
	return (v + align - 1) &^ (align - 1)
}
