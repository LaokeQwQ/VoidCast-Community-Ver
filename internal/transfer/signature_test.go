package transfer

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"

	"github.com/cloudflare/circl/sign/mldsa/mldsa65"
)

func TestPublisherKeyFilesAreVersionedAndRoleBound(t *testing.T) {
	dir := t.TempDir()
	priv, pub := filepath.Join(dir, "publisher.key"), filepath.Join(dir, "transfer.pub")
	if err := GenerateKeys(priv, pub); err != nil {
		t.Fatal(err)
	}
	contents, err := os.ReadFile(pub)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.HasPrefix(contents, []byte("voidcast-asset-v2:ML-DSA-65:public:")) {
		t.Fatal("missing public key header")
	}
	if _, err := LoadPublicKey(priv); err == nil {
		t.Fatal("private seed accepted as public key")
	}
	if _, err := readKey(pub, seedPrefix, mldsa65.SeedSize); err == nil {
		t.Fatal("public key accepted as private seed")
	}
	testFile := filepath.Join(dir, "test.pub")
	write := func(data []byte) {
		t.Helper()
		if err := os.WriteFile(testFile, data, 0600); err != nil {
			t.Fatal(err)
		}
	}
	value := bytes.TrimSuffix(contents, []byte("\n"))
	for _, ending := range []string{"", "\n", "\r\n"} {
		write(append(bytes.Clone(value), ending...))
		if _, err := LoadPublicKey(testFile); err != nil {
			t.Errorf("ending %q: %v", ending, err)
		}
	}
	legacy := base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{1}, 32))
	for name, data := range map[string][]byte{
		"legacy": []byte(legacy + "\n"), "empty": nil,
		"without header":  value[len(publicPrefix):],
		"wrong role":      bytes.Replace(value, []byte(":public:"), []byte(":seed:"), 1),
		"wrong algorithm": bytes.Replace(value, []byte("ML-DSA-65"), []byte("ML-DSA-44"), 1),
		"zero":            encodeKey(publicPrefix, make([]byte, mldsa65.PublicKeySize)),
		"truncated":       value[:len(value)-4], "oversize": bytes.Repeat([]byte("a"), 4097),
		"embedded newline": bytes.Replace(value, []byte("public:"), []byte("public:\n"), 1),
		"extra line":       append(bytes.Clone(value), '\n', '\n'),
	} {
		write(data)
		if _, err := LoadPublicKey(testFile); err == nil {
			t.Errorf("%s: accepted malformed public key", name)
		}
	}
	for _, data := range [][]byte{[]byte(legacy), encodeKey(seedPrefix, make([]byte, mldsa65.SeedSize)), []byte(publicPrefix + legacy)} {
		write(data)
		output := filepath.Join(dir, "invalid.voidasset.json")
		if err := SignFile(t.Context(), testFile, "../../assets/samples/stage_kinetic_loop.gif", "https://example.test/one.gif", output); err == nil || !strings.Contains(err.Error(), "publisher seed") {
			t.Fatalf("expected a seed format error, got %v", err)
		}
		if _, err := os.Stat(output); !errors.Is(err, os.ErrNotExist) {
			t.Fatal("unexpected manifest after rejected seed")
		}
	}
}

func TestMediaSignatureEnvelopeAndContext(t *testing.T) {
	x := makeFixture(t, []byte("sample"), "https://example.test/loop.mov")
	m := x.signed
	if m.Asset.Version != 2 || m.Asset.Algorithm != "ML-DSA-65" || len(m.Signature) != 3309 || len(x.key.public.Bytes()) != 1952 {
		t.Fatal("unexpected media format")
	}
	for name, change := range map[string]func(*manifest){
		"version":         func(m *manifest) { m.Asset.Version = 1 },
		"no algorithm":    func(m *manifest) { m.Asset.Algorithm = "" },
		"other algorithm": func(m *manifest) { m.Asset.Algorithm = "ML-DSA-87" },
		"truncated":       func(m *manifest) { m.Signature = m.Signature[:len(m.Signature)-1] },
		"empty":           func(m *manifest) { m.Signature = nil },
		"extended":        func(m *manifest) { m.Signature = append(bytes.Clone(m.Signature), 0) },
	} {
		changed := m
		change(&changed)
		if _, err := verifyManifest(changed.encode(), x.key); err == nil {
			t.Errorf("%s: accepted wrong envelope", name)
		}
	}
	pub, priv, err := mldsa65.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	// Even when the signer is trusted, a signature for a different
	// application context is not a media signature.
	if err := mldsa65.SignTo(priv, m.Asset.signedBytes(), []byte("Example/other-use"), true, m.Signature); err != nil {
		t.Fatal(err)
	}
	if _, err := verifyManifest(m.encode(), PublisherKey{pub}); err == nil {
		t.Fatal("accepted a non-media context")
	}
	if _, _, err := New(Config{Cache: t.TempDir(), Workers: 1, DownloadIP: "127.0.0.1", LANIP: "0.0.0.0"}); err == nil {
		t.Fatal("missing publisher accepted")
	}
}

func TestReissuedManifestRechecksCacheWithoutDownloading(t *testing.T) {
	var requests atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { requests.Add(1); w.WriteHeader(404) }))
	defer srv.Close()
	x := makeFixture(t, []byte("existing local clip"), srv.URL)
	s := x.newService(t)
	p := peer{service: s}
	a := x.signed.Asset
	media := filepath.Join(s.cache, a.filename())
	if err := os.WriteFile(media, x.payload, 0600); err != nil {
		t.Fatal(err)
	}
	receipt := filepath.Join(s.cache, a.SHA256+".receipt")
	legacy := bytes.Replace(x.signed.encode(), []byte(`"version": 2`), []byte(`"version": 1`), 1)
	legacy = bytes.Replace(legacy, []byte(`"algorithm": "ML-DSA-65",`), nil, 1)
	if err := os.WriteFile(receipt, legacy, 0600); err != nil {
		t.Fatal(err)
	}
	if _, ok := p.approved(a.SHA256); ok {
		t.Fatal("pre-migration receipt was shared")
	}
	if _, err := s.Fetch(t.Context(), receipt, nil); err == nil || !strings.Contains(err.Error(), "v2") {
		t.Fatalf("old manifest did not request reissue: %v", err)
	}
	localPub := filepath.Join(filepath.Dir(x.path), "studio.pub")
	if err := VerifyLocal(t.Context(), localPub, x.path, media); err != nil {
		t.Fatal(err)
	}
	if _, ok := p.approved(a.SHA256); ok {
		t.Fatal("offline verification changed LAN state")
	}
	got, err := s.Fetch(t.Context(), x.path, nil)
	if err != nil || got.Source != "cache" || got.Path != media {
		t.Fatalf("cache adoption: %+v, %v", got, err)
	}
	if _, ok := p.approved(a.SHA256); !ok {
		t.Fatal("receipt was not refreshed")
	}
	if requests.Load() != 0 {
		t.Fatal("contacted origin for a cached file")
	}
	ctx, cancel := context.WithCancel(t.Context())
	cancel()
	if err := VerifyLocal(ctx, localPub, x.path, media); !errors.Is(err, context.Canceled) {
		t.Fatalf("verification ignored cancellation: %v", err)
	}
	if err := os.WriteFile(media, bytes.Repeat([]byte{2}, len(x.payload)), 0600); err != nil {
		t.Fatal(err)
	}
	if err := VerifyLocal(t.Context(), localPub, x.path, media); !errors.Is(err, errDigest) {
		t.Fatalf("same-size file mismatch: %v", err)
	}
}
