package sync

import "testing"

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
