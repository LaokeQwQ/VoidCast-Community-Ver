package transfer

import (
	"bytes"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"fmt"
	"os"
	"path/filepath"

	"github.com/cloudflare/circl/sign/mldsa/mldsa65"
)

// Size alone cannot distinguish a new publisher seed from a legacy key.
// The file format identifies both the protocol and the key's role.
const (
	publisherKeyPrefix = "voidcast-asset-v2:" + SignatureAlgorithm + ":"
	publicPrefix       = publisherKeyPrefix + "public:"
	seedPrefix         = publisherKeyPrefix + "seed:"
)

// PublisherKey holds a parsed, immutable trust anchor shared by fetch and LAN.
// Its zero value is not trusted.
type PublisherKey struct {
	public *mldsa65.PublicKey
}

func encodeKey(prefix string, raw []byte) []byte {
	encoded := make([]byte, len(prefix), len(prefix)+base64.StdEncoding.EncodedLen(len(raw))+1)
	copy(encoded, prefix)
	return append(base64.StdEncoding.AppendEncode(encoded, raw), '\n')
}

func readKey(path, prefix string, size int) ([]byte, error) {
	n := base64.StdEncoding.EncodedLen(size)
	data, err := readFile(path, int64(len(prefix)+n+2))
	if err != nil {
		return nil, err
	}
	defer clear(data)
	invalid := ErrPublisherKey
	if prefix == seedPrefix {
		invalid = errors.New("expected an ML-DSA-65 v2 publisher seed; create a fresh key pair with voidcast-sign keygen")
	}
	// Permit a single editor-added LF or CRLF; never trim embedded whitespace.
	line, lf := bytes.CutSuffix(data, []byte("\n"))
	if lf {
		line = bytes.TrimSuffix(line, []byte("\r"))
	}
	encoded, ok := bytes.CutPrefix(line, []byte(prefix))
	if !ok || len(encoded) != n || bytes.IndexAny(encoded, "\r\n") >= 0 {
		return nil, invalid
	}
	raw, err := base64.StdEncoding.Strict().AppendDecode(nil, encoded)
	if err != nil || len(raw) != size || bytes.Equal(raw, make([]byte, size)) {
		clear(raw)
		return nil, invalid
	}
	return raw, nil
}

// LoadPublicKey reads the explicit publisher key selected by the operator.
// A manifest can never supply its own trust anchor.
func LoadPublicKey(path string) (PublisherKey, error) {
	raw, err := readKey(path, publicPrefix, mldsa65.PublicKeySize)
	if err != nil {
		return PublisherKey{}, err
	}
	var public mldsa65.PublicKey
	if err := public.UnmarshalBinary(raw); err != nil {
		return PublisherKey{}, err
	}
	return PublisherKey{&public}, nil
}

// GenerateKeys writes a publisher-only seed and a separate public key for Studio.
func GenerateKeys(privatePath, publicPath string) error {
	// Catch a predictable second-output failure before creating a private file.
	// createFile still uses O_EXCL in case the destination changes after this check.
	private, err := filepath.Abs(privatePath)
	if err != nil {
		return err
	}
	public, err := filepath.Abs(publicPath)
	if err != nil {
		return err
	}
	if private == public {
		return errors.New("choose distinct private and public output files")
	}
	if _, err := os.Lstat(public); err == nil {
		return fmt.Errorf("public output: %w", os.ErrExist)
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	dir, err := os.Stat(filepath.Dir(public))
	if err != nil {
		return err
	}
	if !dir.IsDir() {
		return errors.New("public output directory is missing")
	}
	pub, key, err := mldsa65.GenerateKey(rand.Reader)
	if err != nil {
		return err
	}
	seed := key.Seed()
	defer clear(seed)
	if len(seed) != mldsa65.SeedSize {
		return errors.New("publisher seed unavailable")
	}
	privateFile := encodeKey(seedPrefix, seed)
	defer clear(privateFile)
	if err = createFile(private, privateFile); err != nil {
		return err
	}
	if err = createFile(public, encodeKey(publicPrefix, pub.Bytes())); err != nil {
		return fmt.Errorf("private key created but could not create public key: %w", err)
	}
	return nil
}
