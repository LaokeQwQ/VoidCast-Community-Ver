package ndi

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"os"
	"slices"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"
	"unsafe"
)

const (
	maxNameBytes     = 512
	maxSources       = 128
	maxNativeSources = 4096
	discoveryWindow  = 2500 * time.Millisecond
	// A fresh finder can miss the first Bonjour announcement even for
	// a source selected seconds ago. Leave room for the next one without
	// delaying a successful attach, or a populated source list.
	discoveryLimit   = 2 * discoveryWindow
	discoveryRecheck = 250 * time.Millisecond
	// Leave time for another announcement inside the original five seconds.
	rediscoverAfter = 1500 * time.Millisecond
)

// Source is the entire discovery result for a UI row. No address or locator
// crosses the process boundary. A row's identity survives a list reordering.
type Source struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}

func ValidSourceID(id string) bool {
	if len(id) != sha256.Size*2 {
		return false
	}
	for _, c := range id {
		if (c < '0' || c > '9') && (c < 'a' || c > 'f') {
			return false
		}
	}
	return true
}

// 64-bit NDIlib_source_t and NDIlib_find_create_t. Both C strings belong to
// the finder; they must not outlive another get_current_sources or destroy.
type sdkSource struct {
	name, address *byte
}

type findDescriptor struct {
	local         uint8
	groups, extra *byte
}

type finderAPI struct {
	create  func(*findDescriptor) uintptr
	wait    func(uintptr, uint32) bool
	current func(uintptr, *uint32) *sdkSource
	destroy func(uintptr)
}

func (r *Runtime) finder() (finderAPI, error) {
	var api finderAPI
	for name, fn := range map[string]any{
		"NDIlib_find_create_v2":           &api.create,
		"NDIlib_find_wait_for_sources":    &api.wait,
		"NDIlib_find_get_current_sources": &api.current,
		"NDIlib_find_destroy":             &api.destroy,
	} {
		if err := r.bind(name, fn); err != nil {
			return finderAPI{}, err
		}
	}
	return api, nil
}

// Never construct an unbounded slice or convert a potentially unterminated
// source name with a C strlen. Reject invalid or ambiguous display names.
func sourceName(p *byte) string {
	if p == nil {
		return ""
	}
	for i := 0; i <= maxNameBytes; i++ {
		if *(*byte)(unsafe.Add(unsafe.Pointer(p), i)) != 0 {
			continue
		}
		b := unsafe.Slice(p, i)
		if !utf8.Valid(b) {
			return ""
		}
		name := string(b)
		if strings.TrimSpace(name) == "" {
			return ""
		}
		for _, c := range name {
			if unicode.IsControl(c) || unicode.In(c, unicode.Cf, unicode.Zl, unicode.Zp) {
				return ""
			}
		}
		return name
	}
	return ""
}

func (api finderAPI) sources(instance uintptr) ([]sdkSource, error) {
	var count uint32
	p := api.current(instance, &count)
	if count > maxNativeSources || (p == nil && count != 0) {
		return nil, errors.New("invalid or oversized NDI inventory")
	}
	return unsafe.Slice(p, count), nil
}

// A machine may have both local camera sources and our own Program sender.
// Keep the former. For any Program lookalike (including SDK collision
// suffixes) require an independent remote-only finder to confirm it. Never
// accidentally feed our output back into Program if this query fails.
func programName(name string) bool {
	lower := strings.ToLower(name)
	return strings.Contains(lower, "(voidcast program") || strings.HasPrefix(lower, "voidcast program")
}

func sameHost(name, host string) bool {
	head, _, found := strings.Cut(name, " (")
	if !found || host == "" {
		return false
	}
	short := func(s string) string { h, _, _ := strings.Cut(s, "."); return strings.TrimSpace(h) }
	return strings.EqualFold(short(head), short(host))
}

type candidate struct {
	Source
	sdk sdkSource
}

func inventory(all, remote []sdkSource, host string) []candidate {
	other := make(map[string]bool)
	for _, s := range remote {
		if n := sourceName(s.name); n != "" {
			other[n] = true
		}
	}
	entries := make([]candidate, 0, min(len(all), maxSources))
	counts := make(map[string]int)
	for _, s := range all {
		name := sourceName(s.name)
		if name == "" {
			continue
		}
		display := strings.TrimSpace(name)
		counts[display]++
		if counts[display] > 1 || (programName(name) && (sameHost(name, host) || !other[name])) {
			continue
		}
		// Source selectors are ephemeral. If the SDK also supplied a locator,
		// bind the selection to it: a different endpoint reusing the same
		// display name should require a new selection. Never serialize the
		// locator or use it to initiate a connection outside discovery.
		key := name
		if s.address != nil && *s.address != 0 {
			address := sourceName(s.address)
			if address == "" {
				continue
			}
			key += "\x00" + address
		}
		digest := sha256.Sum256([]byte(key))
		entries = append(entries, candidate{Source{ID: hex.EncodeToString(digest[:]), Name: name}, s})
	}
	// Never guess one of two sources presenting the same name.
	entries = slices.DeleteFunc(entries, func(c candidate) bool { return counts[strings.TrimSpace(c.Name)] != 1 })
	slices.SortFunc(entries, func(a, b candidate) int { return strings.Compare(a.Name, b.Name) })
	return entries
}

var errSourceUnavailable = errors.New("selected NDI source is not available")

func (api finderAPI) discover(ctx context.Context, id string, use func([]candidate) error) error {
	// A new receive process can get an empty SDK directory immediately
	// after a successful listing. Reopen the idle finders once, without
	// extending the startup budget or accepting another feed by name.
	deadline := time.Now().Add(discoveryLimit)
	restart, err := api.discoverUntil(ctx, id, use, deadline, id != "")
	if !restart {
		return err
	}
	_, err = api.discoverUntil(ctx, id, use, deadline, false)
	return err
}

// Each attempt owns both finders until use returns. Restart is only true
// before use; a selected stream, even one that fails, is never replayed.
func (api finderAPI) discoverUntil(ctx context.Context, id string, use func([]candidate) error, deadline time.Time, restartIfIdle bool) (restart bool, err error) {
	if err := ctx.Err(); err != nil {
		return false, err
	}
	if id != "" && time.Until(deadline) <= 0 {
		return false, errSourceUnavailable
	}
	finder := api.create(&findDescriptor{local: 1})
	if finder == 0 {
		return false, errors.New("could not create NDI finder")
	}
	defer api.destroy(finder)
	remote := api.create(&findDescriptor{})
	if remote != 0 {
		defer api.destroy(remote)
	}
	host, _ := os.Hostname()
	if id == "" {
		// NDI finders refresh asynchronously; a change notification alone
		// is not a complete inventory. Avoid polling while the list settles.
		timer := time.NewTimer(discoveryWindow)
		defer timer.Stop()
		select {
		case <-ctx.Done():
			return false, ctx.Err()
		case <-timer.C:
		}
	}
	// The remote-only finder is independent. It can confirm a Program
	// source after the local finder has stopped signalling changes.
	var recheck time.Time
	// Discovery often reports a change on the first source. A list needs
	// the full settling window; a selected feed can start as soon as found.
	for {
		if err := ctx.Err(); err != nil {
			return false, err
		}
		remaining := time.Until(deadline)
		if (id != "" || !recheck.IsZero()) && remaining > 0 {
			changed := api.wait(finder, uint32(max(1, min(100, remaining.Milliseconds()))))
			if !changed && time.Now().Before(recheck) && time.Until(deadline) > 0 {
				continue
			}
		}
		if err := ctx.Err(); err != nil {
			return false, err
		}
		sources, err := api.sources(finder)
		if err != nil {
			return false, err
		}
		var peers []sdkSource
		if remote != 0 {
			peers, _ = api.sources(remote)
		}
		rows := inventory(sources, peers, host)
		expired := time.Until(deadline) <= 0
		if id == "" {
			if len(rows) > 0 || expired {
				return false, use(rows)
			}
		} else {
			// Never reset a partial or ambiguous inventory: a remote Program
			// may still be waiting for confirmation from the second finder.
			restartIfIdle = restartIfIdle && len(sources) == 0 && len(peers) == 0
			for _, row := range rows {
				if row.ID == id {
					return false, use([]candidate{row})
				}
			}
			if expired {
				return false, errSourceUnavailable
			}
			if restartIfIdle && time.Until(deadline) <= discoveryLimit-rediscoverAfter {
				return true, nil
			}
		}
		recheck = time.Now().Add(discoveryRecheck)
	}
}

func (r *Runtime) Sources(ctx context.Context) ([]Source, bool, error) {
	api, err := r.finder()
	if err != nil {
		return nil, false, err
	}
	list := make([]Source, 0)
	truncated := false
	err = api.discover(ctx, "", func(rows []candidate) error {
		truncated = len(rows) > maxSources
		for _, row := range rows[:min(len(rows), maxSources)] {
			list = append(list, row.Source)
		}
		return nil
	})
	return list, truncated, err
}
