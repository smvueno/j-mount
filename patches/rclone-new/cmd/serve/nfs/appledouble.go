//go:build unix

// J-MOUNT change to rclone: "._name" files stay on this Mac.
//
// macOS stores file tags and other extended attributes in "._name" files on NFS
// volumes, and some apps (Photoshop's Export) fail when it can not. New ones are
// kept in memory here and never reach the VFS, the cache or the remote, so they
// are gone when rclone stops. Ones already on the remote behave as ordinary files.

package nfs

import (
	"errors"
	"io"
	"os"
	"path"
	"strings"
	"sync"
	"time"

	billy "github.com/go-git/go-billy/v5"
	"github.com/willscott/go-nfs/file"
)

const (
	appleDoubleLimit    = 64 << 20 // bytes held in memory, oldest files dropped first
	appleDoubleMaxFiles = 20000
	appleDoubleFirstID  = uint64(1) << 40 // far from the ids the VFS hands out
)

var errAppleDoubleRename = errors.New("can not rename between a local ._ file and a real file")

// isAppleDouble reports whether the last part of p names a "._" file
func isAppleDouble(p string) bool {
	base := path.Base(p)
	return len(base) > 2 && strings.HasPrefix(base, "._")
}

func adKey(p string) string { return strings.TrimPrefix(path.Clean("/"+p), "/") }

type adFile struct {
	data  []byte
	mode  os.FileMode
	mtime time.Time
	id    uint64
	used  uint64
}

// appleDoubles holds the local files, shared by every FS of one VFS
type appleDoubles struct {
	mu     sync.Mutex
	files  map[string]*adFile
	size   int64
	limit  int64
	lastID uint64
	clock  uint64
}

func newAppleDoubles() *appleDoubles {
	return &appleDoubles{files: map[string]*adFile{}, limit: appleDoubleLimit, lastID: appleDoubleFirstID}
}

func (a *appleDoubles) touch(f *adFile) {
	a.clock++
	f.used = a.clock
}

// drop removes a file. Call with the lock held
func (a *appleDoubles) drop(key string) {
	if f := a.files[key]; f != nil {
		a.size -= int64(len(f.data))
		delete(a.files, key)
	}
}

// evict drops the files used longest ago until the limits hold, never keep. Call with the lock held
func (a *appleDoubles) evict(keep *adFile) {
	for a.size > a.limit || len(a.files) > appleDoubleMaxFiles {
		oldest := ""
		for key, f := range a.files {
			if f != keep && (oldest == "" || f.used < a.files[oldest].used) {
				oldest = key
			}
		}
		if oldest == "" {
			return
		}
		a.drop(oldest)
	}
}

func (a *appleDoubles) open(key string, flag int) (billy.File, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	f := a.files[key]
	switch {
	case f == nil && flag&os.O_CREATE == 0:
		return nil, os.ErrNotExist
	case f == nil:
		a.lastID++
		f = &adFile{mode: 0o644, mtime: time.Now(), id: a.lastID}
		a.files[key] = f
	case flag&os.O_CREATE != 0 && flag&os.O_EXCL != 0:
		return nil, os.ErrExist
	case flag&os.O_TRUNC != 0:
		a.size -= int64(len(f.data))
		f.data, f.mtime = nil, time.Now()
	}
	a.touch(f)
	a.evict(f)
	return &adHandle{a: a, f: f, key: key}, nil
}

// stat returns the file's info, or nil if there is no such local file
func (a *appleDoubles) stat(key string, uid, gid uint32) os.FileInfo {
	a.mu.Lock()
	defer a.mu.Unlock()
	f := a.files[key]
	if f == nil {
		return nil
	}
	a.touch(f)
	return &adInfo{name: path.Base(key), size: int64(len(f.data)), mode: f.mode, mtime: f.mtime,
		sys: &file.FileInfo{Nlink: 1, UID: uid, GID: gid, Fileid: f.id}}
}

// change runs fn on the local file and reports whether there was one
func (a *appleDoubles) change(key string, fn func(*adFile)) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	f := a.files[key]
	if f != nil {
		fn(f)
	}
	return f != nil
}

func (a *appleDoubles) has(key string) bool { return a.change(key, func(*adFile) {}) }

func (a *appleDoubles) remove(key string) bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	_, ok := a.files[key]
	a.drop(key)
	return ok
}

func (a *appleDoubles) rename(from, to string) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if f := a.files[from]; f != nil && from != to {
		a.drop(to)
		delete(a.files, from)
		a.files[to] = f
	}
}

// moveDir moves every local file under from to under to, or drops them if to is ""
func (a *appleDoubles) moveDir(from, to string) {
	a.mu.Lock()
	defer a.mu.Unlock()
	moved := map[string]*adFile{}
	for key, f := range a.files {
		if rest, ok := strings.CutPrefix(key, from+"/"); ok {
			if to == "" {
				a.drop(key)
				continue
			}
			delete(a.files, key)
			moved[to+"/"+rest] = f
		}
	}
	for key, f := range moved {
		a.files[key] = f
	}
}

type adInfo struct {
	name  string
	size  int64
	mode  os.FileMode
	mtime time.Time
	sys   *file.FileInfo
}

func (i *adInfo) Name() string       { return i.name }
func (i *adInfo) Size() int64        { return i.size }
func (i *adInfo) Mode() os.FileMode  { return i.mode }
func (i *adInfo) ModTime() time.Time { return i.mtime }
func (i *adInfo) IsDir() bool        { return false }
func (i *adInfo) Sys() any           { return i.sys }

type adHandle struct {
	a   *appleDoubles
	f   *adFile
	key string
	pos int64
}

// resize sets the length of the file. Call with the lock held
func (h *adHandle) resize(size int64) error {
	if size < 0 || size > h.a.limit {
		return errors.New("local ._ file too large")
	}
	old := int64(len(h.f.data))
	if size <= old {
		h.f.data = h.f.data[:size]
	} else {
		h.f.data = append(h.f.data, make([]byte, size-old)...)
	}
	// an evicted or replaced file no longer counts
	if h.a.files[h.key] == h.f {
		h.a.size += size - old
		h.a.evict(h.f)
	}
	return nil
}

func (h *adHandle) readAt(p []byte, off int64) (int, error) {
	if off < 0 || off >= int64(len(h.f.data)) {
		return 0, io.EOF
	}
	n := copy(p, h.f.data[off:])
	if n < len(p) {
		return n, io.EOF
	}
	return n, nil
}

func (h *adHandle) writeAt(p []byte, off int64) (int, error) {
	if off < 0 {
		return 0, os.ErrInvalid
	}
	if end := off + int64(len(p)); end > int64(len(h.f.data)) {
		if err := h.resize(end); err != nil {
			return 0, err
		}
	}
	h.f.mtime = time.Now()
	return copy(h.f.data[off:], p), nil
}

func (h *adHandle) Name() string { return h.key }

func (h *adHandle) Read(p []byte) (int, error) {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	n, err := h.readAt(p, h.pos)
	h.pos += int64(n)
	return n, err
}

func (h *adHandle) ReadAt(p []byte, off int64) (int, error) {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	return h.readAt(p, off)
}

func (h *adHandle) Write(p []byte) (int, error) {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	n, err := h.writeAt(p, h.pos)
	h.pos += int64(n)
	return n, err
}

func (h *adHandle) WriteAt(p []byte, off int64) (int, error) {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	return h.writeAt(p, off)
}

func (h *adHandle) Seek(offset int64, whence int) (int64, error) {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	switch whence {
	case io.SeekCurrent:
		offset += h.pos
	case io.SeekEnd:
		offset += int64(len(h.f.data))
	}
	if offset < 0 {
		return 0, os.ErrInvalid
	}
	h.pos = offset
	return offset, nil
}

func (h *adHandle) Truncate(size int64) error {
	h.a.mu.Lock()
	defer h.a.mu.Unlock()
	h.f.mtime = time.Now()
	return h.resize(size)
}

func (h *adHandle) Close() error  { return nil }
func (h *adHandle) Lock() error   { return nil }
func (h *adHandle) Unlock() error { return nil }
