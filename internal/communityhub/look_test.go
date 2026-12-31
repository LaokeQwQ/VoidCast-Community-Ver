package communityhub

import (
	"bytes"
	"fmt"
	"os"
	"strings"
	"testing"
)

const minimal = `{"version":1,"name":"Look","author":"Ada","tags":[],"bpm":128,"layers":[0,11,null,null]}`

func TestSharedStudioLook(t *testing.T) {
	data, err := os.ReadFile("../../assets/community/night-signal.json")
	if err != nil {
		t.Fatal(err)
	}
	got, err := decodeLook(data)
	if err != nil {
		t.Fatal(err)
	}
	if got.Version != 1 || got.Name != "Night Signal" || got.Author != "VoidCast" ||
		got.BPM != 128.5 || len(got.Tags) != 2 || got.Tags[1] != "霓虹" ||
		*got.Layers[0] != 6 || *got.Layers[1] != 11 || got.Layers[2] != nil || *got.Layers[3] != 9 {
		t.Fatalf("Look changed: %+v", got)
	}
}

func TestLookValidation(t *testing.T) {
	for _, tc := range []struct {
		fragment, value string
		ok              bool
	}{
		{`"name"`, `"NAME"`, false},
		{`"name"`, `"name":"Ada","name"`, false},
		{`"name"`, `"name":"Ada","na\u006de"`, false},
		{`"name"`, `"path":"stage.png","name"`, false},
		{`"name"`, `"code":"shader","name"`, false},
		{`"version":1`, `"version":2`, false},
		{`"version":1`, `"version":1.0`, false},
		{`"version":1`, `"version":null`, false},
		{`"Look"`, `""`, false},
		{`"Look"`, `" \tX"`, false},
		{`"Look"`, `"X\u3000"`, false},
		{`"Look"`, `"X\u0000Y"`, false},
		{`"Look"`, `"X\u0083Y"`, false},
		{`"Look"`, `"\uD83c\udFa5"`, true},
		{`"Look"`, `"\\ud800"`, true},
		{`"Look"`, `"\ud800"`, false},
		{`"Look"`, `"\ud800\ud801"`, false},
		{`"Look"`, `"\udfff"`, false},
		{`"Look"`, fmt.Sprintf("%q", strings.Repeat("🎥", 64)), true},
		{`"Look"`, fmt.Sprintf("%q", strings.Repeat("🎥", 65)), false},
		{`"Ada"`, fmt.Sprintf("%q", strings.Repeat("李", 48)), true},
		{`"Ada"`, fmt.Sprintf("%q", strings.Repeat("李", 49)), false},
		{`"tags":[],`, "", false},
		{"[]", "null", false},
		{"[]", "[null]", false},
		{"[]", `[""]`, false},
		{"[]", `["1","2","3","4","5","6","7","8"]`, true},
		{"[]", `["1","2","3","4","5","6","7","8","9"]`, false},
		{"[]", fmt.Sprintf("[%q]", strings.Repeat("白", 25)), false},
		{"128", "40", true},
		{"128", "240.0", true},
		{"128", "39.9", false},
		{"128", "240.1", false},
		{"128", "1e100", false},
		{"128", `"128"`, false},
		{`[0,11,null,null]`, `[0,1,2,3,4]`, false},
		{`[0,11,null,null]`, `[0]`, false},
		{`[0,11,null,null]`, `[null,null,null,null]`, false},
		{`[0,11,null,null]`, `[0,12,null,null]`, false},
		{`[0,11,null,null]`, `[0,-1,null,null]`, false},
		{`[0,11,null,null]`, `[0,2.0,null,null]`, false},
		{`[0,11,null,null]`, `[0,"9",null,null]`, false},
		{`[0,11,null,null]`, `[null,null,null,0]`, true},
		{"Look", "\xFF", false},
		{"}", "} {}", false},
		{"}", "}" + strings.Repeat(" ", maxLookBytes-len(minimal)), true},
		{"}", "}" + strings.Repeat(" ", maxLookBytes-len(minimal)+1), false},
	} {
		input := strings.Replace(minimal, tc.fragment, tc.value, 1)
		if _, err := decodeLook([]byte(input)); (err == nil) != tc.ok {
			t.Errorf("decode %.140q: valid=%t, error=%v", input, tc.ok, err)
		}
	}
}

func TestMaxFeedSize(t *testing.T) {
	// HTML-sensitive characters take six bytes each in encoding/json.
	for i := 0; i < maxEntries; i++ {
		name := fmt.Sprintf("%02d%s", i, strings.Repeat("&", 62))
		tags := strings.Repeat(fmt.Sprintf("%q,", strings.Repeat("<", 24)), 8)
		data := strings.NewReplacer("Look", name, "Ada", strings.Repeat(">", 48), "[]", "["+strings.TrimSuffix(tags, ",")+"]").Replace(minimal)
		canonical, err := canonicalLook([]byte(data))
		if err != nil || len(canonical)*maxEntries+maxEntries+32 > maxFeedBytes {
			t.Fatalf("invalid response size per entry: %d, %v", len(canonical), err)
		}
	}
}

func FuzzLookRoundtrip(f *testing.F) {
	f.Add([]byte(minimal))
	f.Add([]byte(strings.Replace(minimal, "Look", `\ud83d\udfff`, 1)))
	f.Fuzz(func(t *testing.T, data []byte) {
		first, err := canonicalLook(data)
		if err != nil {
			return
		}
		second, err := canonicalLook(first)
		if err != nil || !bytes.Equal(first, second) {
			t.Fatalf("unstable representation %s vs %s (%v)", first, second, err)
		}
	})
}
