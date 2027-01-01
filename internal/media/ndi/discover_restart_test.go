package ndi

import (
	"context"
	"errors"
	"testing"
	"testing/synctest"
	"time"
)

// Reproduce the SDK's empty-directory startup after a successful listing.
// The second pair must be new instances, not just reads of the first pair.
func TestSelectedProgramReopensOnlyAnIdleDirectory(t *testing.T) {
	for _, name := range []string{"ready", "empty", "moved", "duplicate", "local only", "peer only", "late peer", "transient", "cancel", "cancel at restart", "create fails", "receiver fails"} {
		t.Run(name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				start := time.Now()
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				feed := mockSource("Camera-A92134 (VoidCast Program)")
				feed.address = mockSource("input-1").name
				rows := []sdkSource{feed, feed}
				id := inventory(rows[:1], rows[:1], "mixer")[0].ID
				if name == "moved" {
					rows[0].address = mockSource("input-2").name
				}
				partial := name == "local only" || name == "peer only" || name == "late peer" || name == "transient"
				active := map[uintptr]bool{}
				var calls, creates, polls int
				check := func(key uintptr) {
					if !active[key] {
						t.Fatalf("use after closing finder %d", key)
					}
				}
				api := finderAPI{
					create: func(d *findDescriptor) uintptr {
						creates++
						if creates > 4 || (creates%2 == 1) != (d.local == 1) || len(active) != (creates-1)%2 {
							t.Fatalf("bad finder order: %d active: %d", creates, len(active))
						}
						if creates == 3 && name == "create fails" {
							return 0
						}
						active[uintptr(creates)] = true
						return uintptr(creates)
					},
					destroy: func(key uintptr) {
						check(key)
						delete(active, key)
						if name == "cancel at restart" && key == 1 {
							cancel()
						}
					},
					wait: func(key uintptr, ms uint32) bool {
						check(key)
						if ms == 0 || ms > 100 {
							t.Fatal("unbounded wait")
						}
						time.Sleep(time.Duration(ms) * time.Millisecond)
						if name == "cancel" && key == 3 {
							cancel()
						}
						return false
					},
					current: func(key uintptr, count *uint32) *sdkSource {
						check(key)
						polls++
						if partial {
							if name == "local only" && key != 1 || name == "peer only" && key != 2 ||
								name == "late peer" && key == 2 && time.Since(start) < 3*time.Second ||
								name == "transient" && (key != 1 || time.Since(start) > time.Second) {
								return nil
							}
						} else if key < 3 || name == "empty" {
							return nil
						}
						*count = 1
						if name == "duplicate" {
							*count = 2
						}
						return &rows[0]
					},
				}
				sentinel := errors.New("receiver stopped")
				err := api.discover(ctx, id, func(selected []candidate) error {
					calls++
					if calls != 1 || len(selected) != 1 || selected[0].ID != id || len(active) != 2 ||
						sourceName(selected[0].sdk.address) != "input-1" {
						t.Fatal("wrong source, retry or finder lifetime")
					}
					if name == "receiver fails" {
						return sentinel
					}
					return nil
				})
				elapsed := time.Since(start)
				wantCreates := 4
				if partial || name == "cancel at restart" {
					wantCreates = 2
				}
				if name == "create fails" {
					wantCreates = 3
				}
				if len(active) != 0 || polls > 50 || creates != wantCreates || elapsed > discoveryLimit {
					t.Fatalf("handles=%v polls=%d creates=%d elapsed=%v", active, polls, creates, elapsed)
				}
				switch name {
				case "ready", "receiver fails", "late peer":
					var want error
					if name == "receiver fails" {
						want = sentinel
					}
					if err != want || calls != 1 || elapsed < rediscoverAfter || elapsed >= discoveryLimit {
						t.Fatalf("attach: %v %d %v", err, calls, elapsed)
					}
				case "cancel", "cancel at restart":
					if calls != 0 || !errors.Is(err, context.Canceled) || elapsed > rediscoverAfter+500*time.Millisecond {
						t.Fatalf("cancel: %v %d %v", err, calls, elapsed)
					}
				case "create fails":
					if err == nil || calls != 0 {
						t.Fatal("could not create replacement")
					}
				default:
					if !errors.Is(err, errSourceUnavailable) || calls != 0 || elapsed != discoveryLimit {
						t.Fatalf("unavailable: %v %d %v", err, calls, elapsed)
					}
				}
			})
		})
	}
}
