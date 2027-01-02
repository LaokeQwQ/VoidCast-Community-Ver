package mod

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

// The Studio tests load these same files via include_str!. This is an offline
// interoperability check of address bases and coarse/fine resolution against
// the existing Go DMX shortcut router, not a second receiver or transmitter.
func TestStudioDMXProfileAddresses(t *testing.T) {
	for _, width := range []int{16, 32} {
		name := fmt.Sprintf("VoidCast-%d.voiddmx.json", width)
		t.Run(name, func(t *testing.T) {
			data, err := os.ReadFile(filepath.Join("..", "..", "docs", "dmx", name))
			if err != nil {
				t.Fatal(err)
			}
			var profile struct {
				Version int
				Source  *string
				Patches []struct {
					Binding struct {
						Universe uint16
						Channel  uint16
						Target   json.RawMessage
					}
					Footprint int
					Offset    int
					Fine      bool
				}
			}
			dec := json.NewDecoder(bytes.NewReader(data))
			dec.DisallowUnknownFields()
			if err := dec.Decode(&profile); err != nil {
				t.Fatal(err)
			}
			wantRows := map[int]int{16: 16, 32: 21}[width]
			if profile.Version != 1 || profile.Source != nil || len(profile.Patches) != wantRows {
				t.Fatalf("unexpected version, source or row count: v%d, source=%v, rows=%d", profile.Version, profile.Source, len(profile.Patches))
			}

			var router ShortcutRouter
			var engine ModEngine
			router.Reset()
			engine.Reset()
			frame := make([]byte, width)
			next := 0
			for i, row := range profile.Patches {
				b := row.Binding
				fine := width == 32 && i < 9
				if b.Universe != 0 || b.Channel != 1 || len(b.Target) == 0 || row.Offset != next || row.Footprint != width || row.Fine != fine {
					t.Fatalf("profile does not match channel chart at row %d: %+v", i, row)
				}
				addr := DMXAddr(b.Universe, b.Channel+uint16(row.Offset))
				if _, err := router.AddBinding(ShortcutBinding{Addr: addr, SlotID: uint16(i), RangeMax: 1}); err != nil {
					t.Fatal(err)
				}
				frame[next] = 0x96
				next++
				if fine {
					frame[next] = 0x34
					next++
				}
			}
			for i, row := range profile.Patches {
				idx := int(row.Binding.Channel) - 1 + row.Offset
				address := DMXAddr(row.Binding.Universe, uint16(idx+1))
				value := float64(frame[idx]) / 255
				want := float64(0x96) / 255
				if row.Fine {
					value = float64(binary.BigEndian.Uint16(frame[idx:])) / 65535
					want = float64(0x9634) / 65535
					if router.HandleInput(&engine, DMXAddr(0, uint16(idx+2)), 1).Matched {
						t.Fatalf("fine byte routed separately at row %d", i)
					}
				}
				got := router.HandleInput(&engine, address, value)
				if !got.Applied || int(got.SlotID) != i || got.Value != want || engine.Slots[i].Value != want {
					t.Fatalf("row %d: %+v, want %v", i, got, want)
				}
			}
			for _, unused := range []ShortcutAddr{DMXAddr(1, 1), DMXAddr(0, 0), DMXAddr(0, uint16(next+1))} {
				if router.HandleInput(&engine, unused, 1).Matched {
					t.Fatalf("unexpected match: %+v", unused)
				}
			}
			var leds [1]LEDFeedbackEvent
			if router.DrainLEDFeedback(leds[:]) != 0 {
				t.Fatal("DMX produced controller feedback")
			}
		})
	}
}
