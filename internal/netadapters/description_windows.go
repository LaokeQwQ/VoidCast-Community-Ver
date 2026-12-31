package netadapters

import (
	"golang.org/x/sys/windows"
	"unsafe"
)

// Device descriptions disambiguate USB RNDIS devices with generic "Ethernet" aliases.
func descriptions() map[int]string {
	result := make(map[int]string)
	n := uint32(15 * 1024)
	for attempt := 0; attempt < 3 && n > 0 && n <= 4<<20; attempt++ {
		buf := make([]byte, n)
		first := (*windows.IpAdapterAddresses)(unsafe.Pointer(&buf[0]))
		flags := uint32(windows.GAA_FLAG_SKIP_ANYCAST | windows.GAA_FLAG_SKIP_MULTICAST | windows.GAA_FLAG_SKIP_DNS_SERVER)
		err := windows.GetAdaptersAddresses(windows.AF_INET, flags, 0, first, &n)
		if err == windows.ERROR_BUFFER_OVERFLOW {
			continue
		}
		if err != nil {
			break
		}
		for ad := first; ad != nil; ad = ad.Next {
			if ad.Description != nil {
				result[int(ad.IfIndex)] = windows.UTF16PtrToString(ad.Description)
			}
		}
		break
	}
	return result
}
