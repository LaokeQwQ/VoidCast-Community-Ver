package sync

import (
	"math"
	"sync"
	"testing"
)

func TestSPSCRingPushPopAndBounds(t *testing.T) {
	var r SPSCRing[ClockEvent]
	r.Reset()

	if _, ok := r.TryPop(); ok {
		t.Fatal("expected empty ring on start")
	}

	for i := uint64(0); i < RingCapacity; i++ {
		if !r.TryPush(ClockEvent{SampleIndex: i, AudioClockNs: i * 1000, BpmX100: 12800}) {
			t.Fatalf("TryPush failed at %d", i)
		}
	}
	if r.TryPush(ClockEvent{SampleIndex: 9999}) {
		t.Fatal("expected TryPush to fail when full")
	}
	if r.Len() != RingCapacity {
		t.Fatalf("Len = %d, want %d", r.Len(), RingCapacity)
	}

	for i := uint64(0); i < RingCapacity; i++ {
		ev, ok := r.TryPop()
		if !ok || ev.SampleIndex != i {
			t.Fatalf("TryPop at %d = (%+v, %v)", i, ev, ok)
		}
	}
	if r.Len() != 0 {
		t.Fatalf("Len = %d, want 0", r.Len())
	}
}

func TestSPSCRingZeroAllocs(t *testing.T) {
	var r SPSCRing[ClockEvent]
	r.Reset()

	ev := ClockEvent{SampleIndex: 1, AudioClockNs: 48000, BpmX100: 12000}
	allocs := testing.AllocsPerRun(1000, func() {
		if !r.TryPush(ev) {
			t.Fatal("push failed")
		}
		got, ok := r.TryPop()
		if !ok || got.SampleIndex != 1 {
			t.Fatal("pop failed")
		}
	})
	if allocs != 0 {
		t.Fatalf("AllocsPerRun = %v, want 0", allocs)
	}
}

func BenchmarkSPSCRingPushPop(b *testing.B) {
	var r SPSCRing[ClockEvent]
	r.Reset()
	ev := ClockEvent{SampleIndex: 1, AudioClockNs: 1000, BpmX100: 12500}

	b.ReportAllocs()
	for b.Loop() {
		if !r.TryPush(ev) {
			b.Fatal("push failed")
		}
		got, ok := r.TryPop()
		if !ok || got.BpmX100 != 12500 {
			b.Fatal("pop failed")
		}
		ev.SampleIndex++
	}
}

func TestSPSCRingUint64WraparoundAndNilGuards(t *testing.T) {
	var nilRing *SPSCRing[ClockEvent]
	nilRing.Reset()
	if nilRing.TryPush(ClockEvent{}) {
		t.Fatal("nil TryPush must return false")
	}
	if _, ok := nilRing.TryPop(); ok {
		t.Fatal("nil TryPop must return false")
	}
	if nilRing.Len() != 0 {
		t.Fatal("nil Len must return 0")
	}

	var r SPSCRing[ClockEvent]
	start := uint64(math.MaxUint64 - 3)
	r.head.Store(start)
	r.tail.Store(start)

	for i := uint64(0); i < 10; i++ {
		if !r.TryPush(ClockEvent{SampleIndex: i + 1}) {
			t.Fatalf("TryPush across uint64 wraparound failed at %d", i)
		}
	}
	if got := r.Len(); got != 10 {
		t.Fatalf("Len across wraparound = %d, want 10", got)
	}
	for i := uint64(0); i < 10; i++ {
		ev, ok := r.TryPop()
		if !ok || ev.SampleIndex != i+1 {
			t.Fatalf("TryPop across wraparound at %d = (%+v, %v)", i, ev, ok)
		}
	}
	if r.Len() != 0 {
		t.Fatalf("Len after drain = %d, want 0", r.Len())
	}
}

func TestSPSCRingConcurrentSPSC(t *testing.T) {
	var r SPSCRing[ClockEvent]
	r.Reset()

	const total = 50_000
	var wg sync.WaitGroup
	wg.Add(2)
	go func() {
		defer wg.Done()
		for i := uint64(1); i <= total; i++ {
			for !r.TryPush(ClockEvent{SampleIndex: i}) {
			}
		}
	}()
	go func() {
		defer wg.Done()
		for i := uint64(1); i <= total; i++ {
			var ev ClockEvent
			var ok bool
			for {
				ev, ok = r.TryPop()
				if ok {
					break
				}
			}
			if ev.SampleIndex != i {
				t.Errorf("out-of-order pop: got %d, want %d", ev.SampleIndex, i)
				return
			}
		}
	}()
	wg.Wait()
}
