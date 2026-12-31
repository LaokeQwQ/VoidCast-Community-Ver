// Package communityhub serves the optional, self-hosted Studio Look feed.
// Only IDs for the built-in generators cross this boundary.
package communityhub

import (
	"bytes"
	"encoding/json"
	"errors"
	"strings"
	"unicode"
	"unicode/utf8"
)

const maxLookBytes = 16 << 10

type look struct {
	Version uint8    `json:"version"`
	Name    string   `json:"name"`
	Author  string   `json:"author"`
	Tags    []string `json:"tags"`
	BPM     float32  `json:"bpm"`
	Layers  []*uint8 `json:"layers"`
}

// decodeLook enforces the same wire format as Studio's community::Look.
// Tokenize the keys explicitly: Go's default struct decoder accepts case
// variants and repeated fields, which Studio would reject.
func decodeLook(data []byte) (look, error) {
	var item look
	if len(data) > maxLookBytes || !utf8.Valid(data) || !json.Valid(data) || !validSurrogates(data) {
		return item, errors.New("expected one UTF-8 JSON object up to 16 KiB")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	start, _ := decoder.Token()
	if start != json.Delim('{') {
		return item, errors.New("expected a Look object")
	}
	fields := map[string]any{
		"version": &item.Version, "name": &item.Name, "author": &item.Author,
		"tags": &item.Tags, "bpm": &item.BPM, "layers": &item.Layers,
	}
	for decoder.More() {
		key, _ := decoder.Token()
		name := key.(string) // json.Valid and a top-level object guarantee a string key
		target, ok := fields[name]
		if !ok {
			return item, errors.New("unknown or repeated Look field")
		}
		if err := decoder.Decode(target); err != nil {
			return item, errors.New("invalid value for " + name)
		}
		delete(fields, name)
	}
	if len(fields) != 0 {
		return item, errors.New("expected version, name, author, tags, bpm and layers")
	}
	switch {
	case item.Version != 1:
		return item, errors.New("expected Look version 1")
	case !validLabel(item.Name, 64):
		return item, errors.New("expected a name of 1-64 characters without controls or outer spaces")
	case !validLabel(item.Author, 48):
		return item, errors.New("expected an author of 1-48 characters without controls or outer spaces")
	case item.Tags == nil || len(item.Tags) > 8:
		return item, errors.New("expected an array of up to 8 tags")
	case item.BPM < 40 || item.BPM > 240:
		return item, errors.New("expected 40-240 BPM")
	case len(item.Layers) != 4:
		return item, errors.New("expected four layers, bottom to top")
	}
	for _, tag := range item.Tags {
		if !validLabel(tag, 24) {
			return item, errors.New("expected tags of 1-24 characters without controls or outer spaces")
		}
	}
	hasGenerator := false
	for _, id := range item.Layers {
		if id == nil {
			continue
		}
		if *id > 11 {
			return item, errors.New("expected generator IDs 0-11 or null")
		}
		hasGenerator = true
	}
	if !hasGenerator {
		return item, errors.New("expected at least one generator")
	}
	return item, nil
}

func validLabel(s string, limit int) bool {
	return s != "" && s == strings.TrimSpace(s) && utf8.RuneCountInString(s) <= limit &&
		strings.IndexFunc(s, unicode.IsControl) < 0
}

// encoding/json silently replaces isolated UTF-16 surrogates with U+FFFD.
// Check escaped pairs before decoding so a published name cannot change.
func validSurrogates(data []byte) bool {
	// json.Valid already checked all escape lengths, hex digits and string boundaries.
	for i := 0; i < len(data); i++ {
		if data[i] != '\\' {
			continue
		}
		i++
		if data[i] != 'u' || (data[i+1] != 'd' && data[i+1] != 'D') {
			continue
		}
		switch data[i+2] {
		case '8', '9', 'a', 'A', 'b', 'B':
			next := i + 5
			if next+6 > len(data) || data[next] != '\\' || data[next+1] != 'u' ||
				!strings.ContainsRune("dD", rune(data[next+2])) ||
				!strings.ContainsRune("cdefCDEF", rune(data[next+3])) {
				return false
			}
			i = next + 5
		case 'c', 'd', 'e', 'f', 'C', 'D', 'E', 'F':
			return false
		}
	}
	return true
}
