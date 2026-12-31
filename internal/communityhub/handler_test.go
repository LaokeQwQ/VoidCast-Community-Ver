package communityhub

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
)

const endpoint = "http://127.0.0.1:47831/v1/looks"

func newHub(t *testing.T, dir, token string) http.Handler {
	t.Helper()
	h, err := Open(dir, token)
	if err != nil {
		t.Fatal(err)
	}
	return h
}

func request(h http.Handler, method, body string, options ...func(*http.Request)) *httptest.ResponseRecorder {
	r := httptest.NewRequest(method, endpoint, strings.NewReader(body))
	if method == "POST" {
		r.Header.Set("Content-Type", "application/json; charset=utf-8")
	}
	for _, fn := range options {
		fn(r)
	}
	w := httptest.NewRecorder()
	h.ServeHTTP(w, r)
	return w
}

func TestPublishListAndReopen(t *testing.T) {
	dir := t.TempDir()
	h := newHub(t, dir, "")
	if w := request(h, "GET", ""); w.Code != 200 || w.Body.String() != `{"looks":[]}` {
		t.Fatalf("empty feed = %d %s", w.Code, w.Body)
	}
	created := request(h, "POST", minimal)
	if created.Code != 201 || created.Body.String() != minimal {
		t.Fatalf("publish = %d %s", created.Code, created.Body)
	}
	same := `{"bpm":128.0, "author":"Ada","name":"\u004c\u006fok","tags":[],"version":1, "layers":[0,11,null,null]}`
	if w := request(h, "POST", same); w.Code != 409 {
		t.Fatalf("duplicate = %d %s", w.Code, w.Body)
	}
	second := strings.Replace(minimal, "Look", "第二幕", 1)
	if w := request(h, "POST", second); w.Code != 201 {
		t.Fatalf("publish second = %d %s", w.Code, w.Body)
	}
	for _, srv := range []http.Handler{h, newHub(t, dir, "")} {
		w := request(srv, "GET", "")
		want := `{"looks":[` + second + "," + minimal + "]}"
		if w.Code != 200 || w.Body.String() != want || w.Header().Get("Content-Length") != strconv.Itoa(len(want)) {
			t.Fatalf("feed = %d %s", w.Code, w.Body)
		}
		if w := request(srv, "POST", minimal); w.Code != 409 {
			t.Fatalf("duplicate after restart = %d", w.Code)
		}
	}
}

func TestRequestErrors(t *testing.T) {
	h := newHub(t, t.TempDir(), "")
	for _, tc := range []struct {
		method, body string
		want         int
		alter        func(*http.Request)
	}{
		{"DELETE", "", 405, nil},
		{"GET", "", 404, func(r *http.Request) { r.URL.Path = "/other" }},
		{"GET", "", 403, func(r *http.Request) { r.Host = "example.org:47831" }},
		{"POST", minimal, 403, func(r *http.Request) { r.Header.Set("Origin", "https://example.org") }},
		{"POST", minimal, 415, func(r *http.Request) { r.Header.Set("Content-Type", "text/plain") }},
		{"POST", minimal, 415, func(r *http.Request) { r.Header.Set("Content-Type", "application/json; charset=latin1") }},
		{"POST", minimal, 415, func(r *http.Request) { r.Header.Set("Content-Encoding", "gzip") }},
		{"POST", "{}", 400, nil},
		{"POST", "[]", 400, nil},
		{"POST", "null", 400, nil},
		{"POST", minimal + strings.Repeat(" ", maxLookBytes), 413, nil},
	} {
		options := []func(*http.Request){}
		if tc.alter != nil {
			options = append(options, tc.alter)
		}
		w := request(h, tc.method, tc.body, options...)
		var message map[string]string
		if w.Code != tc.want || json.Unmarshal(w.Body.Bytes(), &message) != nil || message["error"] == "" {
			t.Errorf("expected %d JSON error, got %d %s", tc.want, w.Code, w.Body)
		}
	}
	if w := request(h, "GET", ""); w.Body.String() != `{"looks":[]}` {
		t.Fatalf("failed requests mutated feed: %s", w.Body)
	}
}

func TestTokenProtectsReadsAndWrites(t *testing.T) {
	const token = "example-token"
	h := newHub(t, t.TempDir(), token)
	for _, method := range []string{"GET", "POST"} {
		for _, headers := range [][]string{nil, {"Bearer invalid"}, {"Bearer " + token, "Bearer " + token}} {
			w := request(h, method, minimal, func(r *http.Request) { r.Header["Authorization"] = headers })
			if w.Code != 401 || w.Header().Get("WWW-Authenticate") == "" || strings.Contains(w.Body.String(), token) {
				t.Fatalf("unexpected authorization response: %d %s", w.Code, w.Body)
			}
		}
		w := request(h, method, minimal, func(r *http.Request) {
			r.Host = "studio.example"
			r.Header.Set("Authorization", "Bearer "+token)
		})
		if w.Code != 200 && w.Code != 201 {
			t.Fatalf("authorized %s: %d %s", method, w.Code, w.Body)
		}
	}
}

func TestConcurrentDuplicate(t *testing.T) {
	dir := t.TempDir()
	h := newHub(t, dir, "")
	const n = 16
	results := make(chan int, n)
	var wg sync.WaitGroup
	for range n {
		wg.Go(func() {
			results <- request(h, "POST", minimal).Code
			w := request(h, "GET", "")
			if w.Body.String() != `{"looks":[`+minimal+"]}" {
				t.Errorf("inconsistent read: %s", w.Body)
			}
		})
	}
	wg.Wait()
	close(results)
	counts := map[int]int{}
	for code := range results {
		counts[code]++
	}
	if counts[201] != 1 || counts[409] != n-1 {
		t.Fatalf("unexpected responses %v", counts)
	}
	if w := request(newHub(t, dir, ""), "GET", ""); w.Body.String() != `{"looks":[`+minimal+"]}" {
		t.Fatalf("inconsistent disk state: %s", w.Body)
	}
}

func TestRollingFeed(t *testing.T) {
	dir := t.TempDir()
	h := newHub(t, dir, "")
	for i := 0; i < maxEntries+2; i++ {
		w := request(h, "POST", strings.Replace(minimal, "Look", fmt.Sprintf("L%d", i), 1))
		if w.Code != 201 {
			t.Fatalf("publish %d: %d %s", i, w.Code, w.Body)
		}
	}
	got := request(newHub(t, dir, ""), "GET", "")
	var res struct {
		Looks []look `json:"looks"`
	}
	if err := json.Unmarshal(got.Body.Bytes(), &res); err != nil || len(res.Looks) != maxEntries {
		t.Fatalf("feed size = %d, %v", len(res.Looks), err)
	}
	for i, item := range res.Looks {
		if expected := fmt.Sprintf("L%d", maxEntries+1-i); item.Name != expected {
			t.Errorf("entry %d = %q, expected %q", i, item.Name, expected)
		}
	}
}

func TestCorruptFeedPreserved(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "looks.json")
	for _, content := range []string{
		"", "{}", "null", "[{}", "[{}]", "[" + minimal + "," + minimal + "]",
		"[" + strings.Repeat(minimal+",", maxEntries) + minimal + "]",
		"[]" + strings.Repeat(" ", maxFeedBytes),
	} {
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := Open(dir, ""); err == nil {
			t.Fatal("accepted invalid feed")
		}
		after, err := os.ReadFile(path)
		if err != nil || !bytes.Equal(after, []byte(content)) {
			t.Fatal("damaged feed overwritten")
		}
	}
}

func TestFailedWriteNotPublished(t *testing.T) {
	dir := t.TempDir()
	h := newHub(t, dir, "")
	if err := os.Mkdir(filepath.Join(dir, "looks.json"), 0o700); err != nil {
		t.Fatal(err)
	}
	if w := request(h, "POST", minimal); w.Code != 500 || strings.Contains(w.Body.String(), dir) {
		t.Fatalf("save error = %d %s", w.Code, w.Body)
	}
	if w := request(h, "GET", ""); w.Body.String() != `{"looks":[]}` {
		t.Fatalf("failed publication visible: %s", w.Body)
	}
	entries, err := os.ReadDir(dir)
	if err != nil || len(entries) != 1 {
		t.Fatal("temporary files left behind")
	}
}

func TestCanceledPublishAndExternalChangesDoNotReplaceFeed(t *testing.T) {
	dir := t.TempDir()
	h := newHub(t, dir, "")
	if got := request(h, "POST", minimal); got.Code != 201 {
		t.Fatal(got.Code)
	}
	other := strings.Replace(minimal, "Look", "Another", 1)
	orig := "[" + minimal + "]"
	file := filepath.Join(dir, "looks.json")
	check := func(disk string) {
		t.Helper()
		got, err := os.ReadFile(file)
		if err != nil || string(got) != disk {
			t.Fatalf("feed changed on disk: %s (%v)", got, err)
		}
		if w := request(h, "GET", ""); w.Body.String() != "{\"looks\":"+orig+"}" {
			t.Fatalf("feed changed in memory: %s", w.Body)
		}
		if files, err := os.ReadDir(dir); err != nil || len(files) != 1 {
			t.Fatalf("leaked snapshot: %v %v", files, err)
		}
	}
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	if w := request(h, "POST", other, func(r *http.Request) { *r = *r.WithContext(ctx) }); w.Code == http.StatusCreated {
		t.Error("canceled publish acknowledged")
	}
	check(orig)
	for _, changed := range []string{"[]", "corrupt", ""} {
		if err := os.WriteFile(file, []byte(changed), 0o600); err != nil {
			t.Fatal(err)
		}
		if w := request(h, "POST", other); w.Code != http.StatusInternalServerError {
			t.Error("unexpected response after external change", w.Code)
		}
		check(changed)
	}
	if err := os.WriteFile(file, []byte(orig), 0o600); err != nil {
		t.Fatal(err)
	}
	if w := request(h, "POST", other); w.Code != http.StatusCreated {
		t.Fatalf("retry after restore: %d", w.Code)
	}
}
