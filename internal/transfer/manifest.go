// Package transfer fetches signed, data-only media for the desktop Studio.
package transfer

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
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
)

const (
	manifestLimit = 16 << 10
	assetLimit    = 64 << 30
	domain        = "VoidCast media v1\n"
)

// Asset fields are the signed payload. Filenames are always derived locally.
type Asset struct {
	Version   int    `json:"version"`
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
	if a.Version != 1 || a.Size < 1 || a.Size > assetLimit {
		return errors.New("expected v1 media between 1 byte and 64 GiB")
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
	return append([]byte(domain), data...)
}

func (m manifest) encode() []byte {
	out, _ := json.MarshalIndent(m, "", "  ")
	return append(out, '\n')
}

func verifyManifest(data []byte, key ed25519.PublicKey) (manifest, error) {
	var m manifest
	if len(key) != ed25519.PublicKeySize || len(data) > manifestLimit || json.Unmarshal(data, &m) != nil {
		return manifest{}, errors.New("expected a signed VoidCast media manifest up to 16 KiB")
	}
	// Accept whitespace changes but reject unknown, repeated or alternate field names.
	var compact bytes.Buffer
	canonical, _ := json.Marshal(m)
	if json.Compact(&compact, data) != nil || !bytes.Equal(compact.Bytes(), canonical) {
		return manifest{}, errors.New("unexpected manifest fields or encoding, re-export with voidcast-sign")
	}
	if !ed25519.Verify(key, m.Asset.signedBytes(), m.Signature) {
		return manifest{}, errors.New("asset signature does not match the trusted publisher")
	}
	return m, m.Asset.validate()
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

func readKey(path string, size int) ([]byte, error) {
	data, err := readFile(path, 512)
	if err != nil {
		return nil, err
	}
	key, err := base64.StdEncoding.Strict().DecodeString(strings.TrimSpace(string(data)))
	if err != nil || len(key) != size {
		return nil, errors.New("expected a base64 Ed25519 key")
	}
	return key, nil
}

func LoadPublicKey(path string) (ed25519.PublicKey, error) {
	return readKey(path, ed25519.PublicKeySize)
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

// GenerateKeys creates one base64 seed for the publisher and one public key for Studio.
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
	pub, key, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		return err
	}
	if err = createFile(privatePath, []byte(base64.StdEncoding.EncodeToString(key.Seed())+"\n")); err != nil {
		return err
	}
	if err = createFile(publicPath, []byte(base64.StdEncoding.EncodeToString(pub)+"\n")); err != nil {
		return fmt.Errorf("private key created but could not create public key: %w", err)
	}
	return nil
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
	seed, err := readKey(privatePath, ed25519.SeedSize)
	if err != nil {
		return err
	}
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
	a := Asset{Version: 1, URL: origin, Size: info.Size(), SHA256: hash, Extension: strings.ToLower(strings.TrimPrefix(filepath.Ext(input), "."))}
	if err = a.validate(); err != nil {
		return err
	}
	m := manifest{Asset: a, Signature: ed25519.Sign(ed25519.NewKeyFromSeed(seed), a.signedBytes())}
	data := m.encode()
	if len(data) > manifestLimit {
		return errors.New("encoded manifest exceeds 16 KiB")
	}
	return createFile(output, data)
}
