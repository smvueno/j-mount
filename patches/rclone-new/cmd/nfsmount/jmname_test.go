//go:build unix

package nfsmount

import (
	"context"
	"encoding/binary"
	"strings"
	"testing"
	"unicode/utf8"

	"github.com/rclone/rclone/cmd/mountlib"
	"github.com/rclone/rclone/cmd/serve/nfs"
	"github.com/rclone/rclone/fs/object"
	"github.com/rclone/rclone/vfs"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
	"golang.org/x/text/unicode/norm"
)

func TestJMMntFrom(t *testing.T) {
	nfd := norm.NFD.String("写真のフォルダ ガギグ") // decomposed, as macOS file names can be
	for in, want := range map[string]string{
		"J-MOUNT:/Team Files":    "J-MOUNT:/Team Files",
		"J-MOUNT:/Photos (NAS)":  "J-MOUNT:/Photos (NAS)",
		"J-MOUNT:/a:b":           "J-MOUNT:/a-b",
		"J-MOUNT:/[Client] 写真":   "J-MOUNT:/[Client] 写真",
		"J-MOUNT:/tab\there\x00": "J-MOUNT:/tabhere",
		"J-MOUNT:/" + nfd:        "J-MOUNT:/" + nfd,
		"J-MOUNT:/":              "J-MOUNT:/",
		"J-M@OUNT[1]/x:/D":       "J-M-OUNT(1)-x:/D",
		"J-MOUNT:/a//b/":         "J-MOUNT:/a/b",
	} {
		srv, comps := jmMntFrom(in)
		assert.Equal(t, want, srv+":/"+strings.Join(comps, "/"), in)
	}
	for _, in := range []string{":/x", "   :/x", strings.Repeat("s", 85) + ":/x"} {
		srv, _ := jmMntFrom(in)
		assert.Equal(t, "", srv, in)
	}
	// too long: cut on a whole character, never between a letter and its accent; fits MNAMELEN with its NUL
	for _, name := range []string{strings.Repeat("写", 60), strings.Repeat("x", 200), strings.Repeat(norm.NFD.String("ガ"), 40)} {
		srv, comps := jmMntFrom("J-MOUNT:/" + name)
		got := srv + ":/" + strings.Join(comps, "/")
		assert.True(t, utf8.ValidString(got), got)
		assert.True(t, strings.HasSuffix(got, "…"), got)
		assert.LessOrEqual(t, len(got)+1, jmMntFromMax, got)
		assert.Greater(t, len(got)+1, jmMntFromMax-8, got)
		kept := strings.TrimSuffix(comps[0], "…")
		assert.True(t, strings.HasPrefix(name, kept))
		assert.False(t, jmIsMark(name[len(kept):]), "cut between a letter and its mark")
	}
	// a long first part with a second part: the second is left out when it cannot fit at all
	srv, comps := jmMntFrom("J-MOUNT:/" + strings.Repeat("y", 78) + "/zzzz")
	assert.Equal(t, "J-MOUNT", srv)
	assert.Equal(t, []string{strings.Repeat("y", 78)}, comps)
}

// read back the XDR mount arguments
func TestJMMountArgs(t *testing.T) {
	fh := []byte{1, 2, 3, 4, 5}
	b := jmMountArgs("J-MOUNT", "127.0.0.1", 51234, []string{"My Drive"}, fh, true)
	p := 0
	u := func() uint32 { v := binary.BigEndian.Uint32(b[p:]); p += 4; return v }
	s := func() string { n := int(u()); v := string(b[p : p+n]); p += (n + 3) &^ 3; return v }
	assert.Equal(t, uint32(jmArgsVersionXDR), u())
	assert.Equal(t, uint32(len(b)), u())
	assert.Equal(t, uint32(0), u())
	assert.Equal(t, uint32(2), u())
	bm0, bm1 := u(), u()
	assert.Equal(t, uint32(1<<0|1<<1|1<<11|1<<14|1<<15|1<<16|1<<20|1<<21), bm0)
	assert.Equal(t, uint32(0), bm1)
	rest := uint32(len(b) - p - 4)
	assert.Equal(t, rest, u())
	assert.Equal(t, []uint32{1, 1 << 5, 1, 1 << 5}, []uint32{u(), u(), u(), u()}) // flags: call UMNT on unmount
	assert.Equal(t, uint32(3), u())
	assert.Equal(t, uint32(jmLockModeLocal), u())
	assert.Equal(t, "tcp4", s())
	assert.Equal(t, []uint32{51234, 51234}, []uint32{u(), u()})
	assert.Equal(t, string(fh), s())
	assert.Equal(t, []uint32{1, 1}, []uint32{u(), u()})
	assert.Equal(t, "J-MOUNT", s())
	assert.Equal(t, uint32(1), u())
	assert.Equal(t, "127.0.0.1", s())
	assert.Equal(t, []uint32{0, 1}, []uint32{u(), u()}) // no server info, one path component
	assert.Equal(t, "My Drive", s())
	assert.Equal(t, uint32(0), u()) // no location info
	assert.Equal(t, len(b), p)
	// no locallocks: no lock mode; a path of two parts
	b = jmMountArgs("D", "::1", 1, []string{"a", "b"}, fh, false)
	assert.Equal(t, uint32(0), binary.BigEndian.Uint32(b[16:])&(1<<11))
	assert.Contains(t, string(b), "tcp6")
	assert.Contains(t, string(b), "\x00\x00\x00\x02\x00\x00\x00\x01a\x00\x00\x00\x00\x00\x00\x01b")
}

// The MOUNT call against rclone's own NFS server returns the handle the server gives for its root.
func TestJMRootHandle(t *testing.T) {
	opt := nfs.Opt
	opt.ListenAddr = "127.0.0.1:0"
	opt.HandleCacheDir = t.TempDir()
	s, err := nfs.NewServer(context.Background(), vfs.New(context.Background(), object.MemoryFs, nil), &opt)
	require.NoError(t, err)
	go func() { _ = s.Serve() }()
	defer func() { _ = s.Shutdown() }()
	fh, err := jmRootHandle(s.Addr().String(), "/")
	require.NoError(t, err)
	assert.NotEmpty(t, fh)
	again, err := jmRootHandle(s.Addr().String(), "/")
	require.NoError(t, err)
	assert.Equal(t, fh, again)
	_, err = jmRootHandle("127.0.0.1:1", "/")
	assert.Error(t, err)
}

func TestJMOptionsDecideTheWay(t *testing.T) {
	t.Setenv(jmFromEnv, "J-MOUNT:/D")
	ran := 0
	fallback := func() ([]byte, error) { ran++; return nil, nil }
	// an option only the mount command knows: the mount command runs (nothing is mounted by name)
	_, _ = jmMountOr("127.0.0.1:1", "/nonexistent", &mountlib.Options{ExtraOptions: []string{"nobrowse"}}, fallback)
	assert.Equal(t, 1, ran)
	_, _ = jmMountOr("127.0.0.1:1", "/nonexistent", &mountlib.Options{ExtraFlags: []string{"-x"}}, fallback)
	assert.Equal(t, 2, ran)
	t.Setenv(jmFailEnv, "1")
	_, _ = jmMountOr("127.0.0.1:1", "/nonexistent", &mountlib.Options{ExtraOptions: []string{"locallocks"}}, fallback)
	assert.Equal(t, 3, ran)
	t.Setenv(jmFromEnv, "")
	t.Setenv(jmFailEnv, "")
	_, _ = jmMountOr("127.0.0.1:1", "/nonexistent", &mountlib.Options{}, fallback)
	assert.Equal(t, 4, ran)
}
