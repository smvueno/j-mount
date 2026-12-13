//go:build unix

package nfs

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/vfs"
	"github.com/rclone/rclone/vfs/vfscommon"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
)

// rclone keeps no list of deletions, so J-MOUNT has it write one line for each.
func TestDeletionsAreNoted(t *testing.T) {
	ctx := t.Context()
	log := filepath.Join(t.TempDir(), "deleted")
	t.Setenv("JM_DELETED_LOG", log)
	remote := t.TempDir()
	require.NoError(t, os.MkdirAll(filepath.Join(remote, "shoot"), 0777))
	require.NoError(t, os.WriteFile(filepath.Join(remote, "shoot", "a.jpg"), []byte("12345"), 0666))
	require.NoError(t, os.WriteFile(filepath.Join(remote, "shoot", "old name"), []byte("x"), 0666))
	f, err := fs.NewFs(ctx, remote)
	require.NoError(t, err)
	opt := vfscommon.Opt
	opt.CacheMode = vfscommon.CacheModeFull
	v := vfs.New(ctx, f, &opt)
	defer v.Shutdown()
	bfs := newFS(v)

	// none of these is a deletion on the drive
	fh, err := bfs.Create("shoot/._a.jpg")
	require.NoError(t, err)
	require.NoError(t, fh.Close())
	require.NoError(t, bfs.Remove("shoot/._a.jpg"))
	require.NoError(t, bfs.Rename("shoot/old name", "shoot/new name"))
	assert.Error(t, bfs.Remove("shoot"), "not empty")
	assert.Error(t, bfs.Remove("shoot/missing"))
	_, err = os.Stat(log)
	assert.True(t, os.IsNotExist(err))

	require.NoError(t, bfs.Remove("/shoot/a.jpg"))
	require.NoError(t, bfs.Remove("shoot/new name"))
	require.NoError(t, bfs.Remove("shoot"))
	// macOS does not remove a file that is still open: it renames it to ".nfs…" first
	fh, err = bfs.Create("open.psd")
	require.NoError(t, err)
	require.NoError(t, fh.Close())
	require.NoError(t, bfs.Rename("open.psd", ".nfs.200f.1234"))
	require.NoError(t, bfs.Remove(".nfs.200f.1234"))
	raw, err := os.ReadFile(log)
	require.NoError(t, err)
	var got []deletion
	for _, line := range strings.Split(strings.TrimSpace(string(raw)), "\n") {
		var d deletion
		require.NoError(t, json.Unmarshal([]byte(line), &d))
		assert.NotZero(t, d.Time)
		d.Time = 0
		got = append(got, d)
	}
	assert.Equal(t, []deletion{{Name: "shoot/a.jpg", Size: 5}, {Name: "shoot/new name", Size: 1}, {Name: "shoot", Dir: true}, {Name: "open.psd"}}, got)
}
