// Package transfer fetches signed, data-only media for the desktop Studio.
package transfer

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"net/url"
	"os"
	"path/filepath"
	"strings"

	"github.com/cloudflare/circl/sign/mldsa/mldsa65"
)

const (
	manifestLimit   = 16 << 10
	assetLimit      = 64 << 30
	manifestVersion = 2
	// SignatureAlgorithm identifies the only accepted signature scheme for v2.
	SignatureAlgorithm = "ML-DSA-65"
	mediaContext       = "VoidCast/media/v2"
)

// Stable error categories are forwarded over the Studio control pipe without
// parsing human-readable text or exposing publisher material.
var (
	ErrPublisherKey    = errors.New("expected an ML-DSA-65 v2 transfer.pub from the publisher")
	ErrManifestVersion = errors.New("request a new ML-DSA-65 v2 manifest and transfer.pub from the publisher")
	ErrMediaSignature  = errors.New("asset signature does not match the trusted publisher")
)

// Asset fields are the signed payload. Filenames are always derived locally.
type Asset struct {
	Version   int    `json:"version"`
	Algorithm string `json:"algorithm"`
	URL       string `json:"url"`
	Size      int64  `json:"size"`
	SHA256    string `json:"sha256"`
	Extension string `json:"extension"`
}

type manifest struct {
	Asset     Asset  `json:"asset"`
	Signature []byte `json:"signature"`
}

func (a Asset) filename() string { return a.SHA256 + "." + a.Extension }

func (a Asset) validate() error {
	if a.Version != manifestVersion || a.Algorithm != SignatureAlgorithm {
		return ErrManifestVersion
	}
	if a.Size < 1 || a.Size > assetLimit {
		return errors.New("expected media between 1 byte and 64 GiB")
	}
	switch a.Extension {
	case "mp4", "mov", "mkv", "webm", "avi", "m4v", "hap", "gif", "png", "jpg", "jpeg", "webp", "bmp":
	default:
		return errors.New("unsupported media extension")
	}
	digest, err := hex.DecodeString(a.SHA256)
	if err != nil || len(digest) != sha256.Size || strings.ToLower(a.SHA256) != a.SHA256 {
		return errors.New("invalid SHA-256")
	}
	u, err := url.Parse(a.URL)
	if err != nil || u.Hostname() == "" || u.User != nil || u.Fragment != "" || len(a.URL) > 4096 {
		return errors.New("expected a media URL without credentials or fragment")
	}
	ip, _ := netip.ParseAddr(u.Hostname())
	if u.Scheme != "https" && !(u.Scheme == "http" && ip.IsLoopback()) {
		return errors.New("media origin must use HTTPS or a literal loopback HTTP address")
	}
	return nil
}

func (a Asset) signedBytes() []byte {
	data, _ := json.Marshal(a)
	return data
}

func (m manifest) encode() []byte {
	out, _ := json.MarshalIndent(m, "", "  ")
	return append(out, '\n')
}

func verifyManifest(data []byte, key PublisherKey) (manifest, error) {
	var m manifest
	if key.public == nil || len(data) > manifestLimit || json.Unmarshal(data, &m) != nil {
		return manifest{}, errors.New("expected a signed VoidCast media manifest up to 16 KiB")
	}
	if err := m.Asset.validate(); err != nil {
		return manifest{}, err
	}
	// Accept whitespace changes but reject unknown, repeated or alternate field names.
	var compact bytes.Buffer
	canonical, _ := json.Marshal(m)
	if json.Compact(&compact, data) != nil || !bytes.Equal(compact.Bytes(), canonical) {
		return manifest{}, errors.New("unexpected manifest fields or encoding, re-export with voidcast-sign")
	}
	if len(m.Signature) != mldsa65.SignatureSize ||
		!mldsa65.Verify(key.public, m.Asset.signedBytes(), []byte(mediaContext), m.Signature) {
		return manifest{}, ErrMediaSignature
	}
	return m, nil
}

// MaxManifestBytes is the decoded byte limit shared by the Studio pipe,
// signed manifest verifier and local receipt reader.
const MaxManifestBytes = manifestLimit

// Only the explicit local API, configured publisher files and cache receipts
// use paths. Pin the parent before looking up a single regular file, and check
// the identity and size on the handle that will actually supply the bytes.
func readFile(path string, limit int64) ([]byte, error) {
	dir, name := filepath.Split(path)
	return readFileAt(dir, name, limit)
}

// A remote digest is an object identifier, not a filesystem path. Use the
// configured cache as a separate authority throughout receipt resolution.
func readReceipt(cache, id string) ([]byte, error) {
	var digest [sha256.Size]byte
	if len(id) != hex.EncodedLen(len(digest)) {
		return nil, errors.New("invalid receipt digest")
	}
	if _, err := hex.Decode(digest[:], []byte(id)); err != nil {
		return nil, errors.New("invalid receipt digest")
	}
	canonical := hex.EncodeToString(digest[:])
	if id != canonical {
		return nil, errors.New("expected lowercase receipt digest")
	}
	return readFileAt(cache, canonical+".receipt", manifestLimit)
}

func readFileAt(dir, name string, limit int64) ([]byte, error) {
	if limit < 1 || limit > manifestLimit || !filepath.IsLocal(name) || name == "." ||
		name != filepath.Base(name) || strings.ContainsAny(name, `/\:`) {
		return nil, errors.New("expected a single local file name and bounded size")
	}
	// Split keeps the trailing separator. Remove it for Lstat without
	// stripping the root separator of a Windows drive or UNC share.
	dir, err := filepath.Abs(dir)
	if err != nil {
		return nil, err
	}
	parent, err := os.Lstat(dir)
	if err != nil {
		return nil, err
	}
	if !parent.IsDir() || parent.Mode()&os.ModeSymlink != 0 {
		return nil, errors.New("expected a regular parent directory")
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	pinned, err := root.Stat(".")
	if err != nil || !pinned.IsDir() || !os.SameFile(parent, pinned) {
		return nil, errors.New("could not verify the parent directory")
	}
	info, err := root.Lstat(name)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() < 1 || info.Size() > limit {
		return nil, errors.New("expected a regular file within the size limit")
	}
	f, err := root.Open(name)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	opened, err := f.Stat()
	if err != nil || !opened.Mode().IsRegular() || opened.Size() != info.Size() || !os.SameFile(info, opened) {
		return nil, errors.New("could not verify the opened file")
	}
	data, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil || int64(len(data)) != opened.Size() {
		return nil, errors.New("could not read bounded file")
	}
	return data, nil
}

// createFile installs publisher outputs once without replacing an existing key or manifest.
func createFile(path string, data []byte) error {
	f, err := os.OpenFile(path, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	if _, err = f.Write(data); err == nil {
		err = f.Sync()
	}
	if err = errors.Join(err, f.Close()); err != nil {
		_ = os.Remove(path)
	}
	return err
}

// The transfer code checks cancellation during local hashing as well as network I/O.
type contextReader struct {
	ctx context.Context
	src io.Reader
}

func (r contextReader) Read(p []byte) (int, error) {
	if err := r.ctx.Err(); err != nil {
		return 0, err
	}
	return r.src.Read(p)
}

func digest(ctx context.Context, r io.Reader, size int64) (string, error) {
	h := sha256.New()
	n, err := io.Copy(h, contextReader{ctx, io.LimitReader(r, size+1)})
	if err != nil {
		return "", err
	}
	if n != size {
		return "", errors.New("asset size mismatch")
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// SignFile hashes a local media file without sending it anywhere.
func SignFile(ctx context.Context, privatePath, input, origin, output string) error {
	seed, err := readKey(privatePath, seedPrefix, mldsa65.SeedSize)
	if err != nil {
		return err
	}
	defer clear(seed)
	f, err := os.Open(input)
	if err != nil {
		return err
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() < 1 || info.Size() > assetLimit {
		return errors.New("expected a regular media file between 1 byte and 64 GiB")
	}
	hash, err := digest(ctx, f, info.Size())
	if err != nil {
		return err
	}
	a := Asset{
		Version: manifestVersion, Algorithm: SignatureAlgorithm,
		URL: origin, Size: info.Size(), SHA256: hash,
		Extension: strings.ToLower(strings.TrimPrefix(filepath.Ext(input), ".")),
	}
	if err = a.validate(); err != nil {
		return err
	}
	public, private := mldsa65.NewKeyFromSeed((*[mldsa65.SeedSize]byte)(seed))
	m := manifest{Asset: a, Signature: make([]byte, mldsa65.SignatureSize)}
	if err := mldsa65.SignTo(private, a.signedBytes(), []byte(mediaContext), true, m.Signature); err != nil {
		return fmt.Errorf("sign media manifest: %w", err)
	}
	data := m.encode()
	if len(data) > manifestLimit {
		return errors.New("encoded manifest exceeds 16 KiB")
	}
	// Check the exact published representation with the same verifier Studio uses.
	if _, err := verifyManifest(data, PublisherKey{public}); err != nil {
		return fmt.Errorf("verify new manifest: %w", err)
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	return createFile(output, data)
}

// VerifyLocal checks the publisher, manifest and local bytes without contacting
// the origin, starting a LAN listener or writing a cache receipt.
func VerifyLocal(ctx context.Context, publicPath, manifestPath, mediaPath string) error {
	key, err := LoadPublicKey(publicPath)
	if err != nil {
		return err
	}
	data, err := readFile(manifestPath, manifestLimit)
	if err != nil {
		return err
	}
	m, err := verifyManifest(data, key)
	if err != nil {
		return err
	}
	f, err := openVerified(ctx, mediaPath, m.Asset)
	if err != nil {
		return err
	}
	return f.Close()
}
