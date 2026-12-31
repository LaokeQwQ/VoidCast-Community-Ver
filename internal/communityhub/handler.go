package communityhub

import (
	"crypto/subtle"
	"encoding/json"
	"errors"
	"io"
	"log"
	"mime"
	"net"
	"net/http"
	"strconv"
	"strings"
)

type hub struct {
	feed        *feed
	auth        []byte
	crossOrigin http.CrossOriginProtection
}

// Open creates a handler for a single Hub process. Give each instance its
// own directory and bind to a loopback address when running without a token.
func Open(dir, token string) (http.Handler, error) {
	f, err := openFeed(dir)
	if err != nil {
		return nil, err
	}
	h := &hub{feed: f}
	if token != "" {
		h.auth = []byte("Bearer " + token)
	}
	return h, nil
}

func (h *hub) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.Header().Set("Cache-Control", "no-store")

	if r.URL.Path != "/v1/looks" {
		reject(w, http.StatusNotFound, "expected /v1/looks")
		return
	}
	if h.auth != nil {
		headers := r.Header.Values("Authorization")
		if len(headers) != 1 || subtle.ConstantTimeCompare([]byte(headers[0]), h.auth) != 1 {
			w.Header().Set("WWW-Authenticate", `Bearer realm="VoidCast Hub"`)
			reject(w, http.StatusUnauthorized, "check VOIDCAST_HUB_TOKEN")
			return
		}
	} else if !localHost(r.Host) {
		reject(w, http.StatusForbidden, "expected a local host")
		return
	}

	switch r.Method {
	case http.MethodGet:
		respond(w, http.StatusOK, map[string]any{"looks": h.feed.snapshot()})
	case http.MethodPost:
		if h.crossOrigin.Check(r) != nil {
			reject(w, http.StatusForbidden, "cross-origin publish blocked")
			return
		}
		h.publish(w, r)
	default:
		w.Header().Set("Allow", "GET, POST")
		reject(w, http.StatusMethodNotAllowed, "expected GET or POST")
	}
}

func localHost(host string) bool {
	if name, _, err := net.SplitHostPort(host); err == nil {
		host = name
	}
	return strings.EqualFold(host, "localhost") || net.ParseIP(strings.Trim(host, "[]")).IsLoopback()
}

func (h *hub) publish(w http.ResponseWriter, r *http.Request) {
	kind, params, err := mime.ParseMediaType(r.Header.Get("Content-Type"))
	if err != nil || kind != "application/json" ||
		(params["charset"] != "" && !strings.EqualFold(params["charset"], "utf-8")) ||
		r.Header.Get("Content-Encoding") != "" {
		reject(w, http.StatusUnsupportedMediaType, "send uncompressed UTF-8 application/json")
		return
	}
	data, err := io.ReadAll(http.MaxBytesReader(w, r.Body, maxLookBytes))
	if _, tooLarge := errors.AsType[*http.MaxBytesError](err); tooLarge {
		reject(w, http.StatusRequestEntityTooLarge, "Look exceeds 16 KiB")
		return
	}
	if err != nil {
		reject(w, http.StatusBadRequest, "could not read Look")
		return
	}
	item, err := canonicalLook(data)
	if err != nil {
		reject(w, http.StatusBadRequest, err.Error())
		return
	}
	if err := h.feed.publish(r.Context(), item); err != nil {
		if r.Context().Err() != nil {
			reject(w, http.StatusRequestTimeout, "publish canceled before commit")
			return
		}
		if errors.Is(err, errDuplicate) {
			reject(w, http.StatusConflict, err.Error())
			return
		}
		log.Printf("saving Hub feed: %v", err)
		reject(w, http.StatusInternalServerError, "could not save Look. Check Hub storage")
		return
	}
	respond(w, http.StatusCreated, item)
}

func reject(w http.ResponseWriter, code int, message string) {
	respond(w, code, map[string]string{"error": message})
}

func respond(w http.ResponseWriter, status int, v any) {
	// Send a contiguous response with explicit length even for large lists
	// so native clients can enforce the receive bound before allocation.
	data, err := json.Marshal(v)
	if err != nil {
		data = []byte(`{"error":"could not encode Look"}`)
		status = http.StatusInternalServerError
	}
	w.Header().Set("Content-Length", strconv.Itoa(len(data)))
	w.WriteHeader(status)
	_, _ = w.Write(data)
}
