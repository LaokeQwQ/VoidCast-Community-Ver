package sync

import (
	"sync/atomic"
)

// RingCapacity is the fixed power-of-two capacity of SPSCRing.
const RingCapacity = 1024

// Compile-time invariants: RingCapacity >= 1 and power of two.
const _ uint = RingCapacity - 1

var _ [0]byte = [RingCapacity & (RingCapacity - 1)]byte{}

// ClockEvent is a pointer-free (noscan) audio/stage clock event pushed across the SPSC ring.
type ClockEvent struct {
	SampleIndex  uint64
	AudioClockNs uint64
	BpmX100      uint32
	Flags        uint32
}

// SPSCRing is a cache-line-padded, lock-free single-producer single-consumer ring buffer.
// When instantiated with a pointer-free T (such as ClockEvent), it is completely noscan.
type SPSCRing[T any] struct {
	_    [64]byte
	tail atomic.Uint64 // written by producer
	_    [56]byte
	head atomic.Uint64 // written by consumer
	_    [56]byte
	buf  [RingCapacity]T
}

// Reset clears the ring buffer indices when no concurrent producer/consumer is active.
func (r *SPSCRing[T]) Reset() {
	if r == nil {
		return
	}
	r.tail.Store(0)
	r.head.Store(0)
}

// TryPush enqueues v without blocking or allocating. Returns false if full.
func (r *SPSCRing[T]) TryPush(v T) bool {
	if r == nil {
		return false
	}
	tail := r.tail.Load()
	head := r.head.Load()
	if tail-head >= RingCapacity {
		return false
	}
	r.buf[tail&(RingCapacity-1)] = v
	r.tail.Store(tail + 1)
	return true
}

// TryPop dequeues the oldest element without blocking or allocating. Returns false if empty.
func (r *SPSCRing[T]) TryPop() (T, bool) {
	if r == nil {
		var zero T
		return zero, false
	}
	head := r.head.Load()
	tail := r.tail.Load()
	if head == tail {
		var zero T
		return zero, false
	}
	idx := head & (RingCapacity - 1)
	v := r.buf[idx]
	var zero T
	r.buf[idx] = zero
	r.head.Store(head + 1)
	return v, true
}

// Len returns the approximate number of queued items.
func (r *SPSCRing[T]) Len() uint64 {
	if r == nil {
		return 0
	}
	tail := r.tail.Load()
	head := r.head.Load()
	diff := tail - head
	if diff > RingCapacity {
		return 0
	}
	return diff
}
