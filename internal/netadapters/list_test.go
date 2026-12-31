package netadapters

import (
	"net/netip"
	"testing"
)

func TestRoutingRequiresCurrentLocalAddressOrAutomatic(t *testing.T) {
	adapter := Adapter{IP: netip.MustParseAddr("192.0.2.10")}
	if !Contains(nil, netip.IPv4Unspecified()) || !Contains([]Adapter{adapter}, adapter.IP) {
		t.Fatal("automatic or available route unexpectedly rejected")
	}
	for _, addr := range []string{"192.0.2.11", "239.0.0.1", "::", "::ffff:192.0.2.10"} {
		if Contains([]Adapter{adapter}, netip.MustParseAddr(addr)) {
			t.Fatalf("unexpected fallback for %s", addr)
		}
	}
}
