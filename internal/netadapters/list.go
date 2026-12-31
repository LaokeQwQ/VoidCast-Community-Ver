// Package netadapters lists active IPv4 endpoints for Studio's per-service routing.
package netadapters

import (
	"net"
	"net/netip"
	"slices"
	"strings"
)

type Adapter struct {
	Name   string     `json:"name"`
	IP     netip.Addr `json:"ip"`
	Prefix int        `json:"prefix"`
	Index  int        `json:"index"`
}

func List() ([]Adapter, error) {
	ifaces, err := net.Interfaces()
	if err != nil {
		return nil, err
	}
	details := descriptions()
	out := make([]Adapter, 0, len(ifaces))
	for _, nic := range ifaces {
		if nic.Flags&net.FlagUp == 0 {
			continue
		}
		addresses, err := nic.Addrs()
		if err != nil {
			continue
		}
		name := nic.Name
		if detail := details[nic.Index]; detail != "" && !strings.EqualFold(name, detail) {
			id := strings.ToLower(detail)
			if strings.Contains(id, "rndis") || strings.Contains(id, "remote ndis") {
				name += " (RNDIS)"
			}
		}
		for _, addr := range addresses {
			ip, ok := addr.(*net.IPNet)
			if !ok || ip.IP.To4() == nil {
				continue
			}
			v4 := netip.AddrFrom4([4]byte(ip.IP.To4()))
			if v4.IsUnspecified() || v4.IsMulticast() {
				continue
			}
			prefix, _ := ip.Mask.Size()
			out = append(out, Adapter{name, v4, prefix, nic.Index})
		}
	}
	slices.SortFunc(out, func(a, b Adapter) int {
		if a.IP.IsLoopback() != b.IP.IsLoopback() {
			if a.IP.IsLoopback() {
				return 1
			}
			return -1
		}
		if a.Name != b.Name {
			return strings.Compare(a.Name, b.Name)
		}
		return a.IP.Compare(b.IP)
	})
	return out, nil
}

func Contains(adapters []Adapter, ip netip.Addr) bool {
	if ip == netip.IPv4Unspecified() {
		return true
	}
	return slices.ContainsFunc(adapters, func(ad Adapter) bool { return ad.IP == ip })
}
