//go:build go1.27

package transfer

import (
	"crypto/mldsa"
	"crypto/rand"
	"testing"
)

// Exercise both directions against an independent FIPS 204 implementation
// without raising the minimum macOS version for production builds.
func TestMediaMLDSA65Interop(t *testing.T) {
	x := makeFixture(t, []byte("clip"), "https://example.test/asset.mov")
	pk, err := mldsa.NewPublicKey(mldsa.MLDSA65(), x.key.public.Bytes())
	if err != nil {
		t.Fatal(err)
	}
	opts := &mldsa.Options{Context: "VoidCast/media/v2"}
	m := x.signed
	if err := mldsa.Verify(pk, m.Asset.signedBytes(), m.Signature, opts); err != nil {
		t.Fatal(err)
	}
	other, err := mldsa.GenerateKey(mldsa.MLDSA65())
	if err != nil {
		t.Fatal(err)
	}
	m.Signature, err = other.Sign(rand.Reader, m.Asset.signedBytes(), opts)
	if err != nil {
		t.Fatal(err)
	}
	pubFile := t.TempDir() + "/transfer.pub"
	if err := createFile(pubFile, encodeKey(publicPrefix, other.PublicKey().Bytes())); err != nil {
		t.Fatal(err)
	}
	key, err := LoadPublicKey(pubFile)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := verifyManifest(m.encode(), key); err != nil {
		t.Fatal(err)
	}
}
