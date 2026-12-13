//go:build unix

package nfs

import (
	"io"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/vfs"
	"github.com/rclone/rclone/vfs/vfscommon"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
	"github.com/willscott/go-nfs/file"
)

// macOS keeps file tags and the like in "._name" files on NFS volumes.
// They must work for the Mac and never reach the remote.
func TestAppleDoubleStaysLocal(t *testing.T) {
	ctx := t.Context()
	remote := t.TempDir()
	f, err := fs.NewFs(ctx, remote)
	require.NoError(t, err)
	opt := vfscommon.Opt
	opt.CacheMode = vfscommon.CacheModeFull
	opt.WriteBack = fs.Duration(10 * time.Millisecond)
	v := vfs.New(ctx, f, &opt)
	defer v.Shutdown()
	bfs := newFS(v)
	require.NoError(t, bfs.MkdirAll("dir", 0777))

	write := func(name, data string) {
		fh, err := bfs.Create(name)
		require.NoError(t, err)
		_, err = fh.Write([]byte(data))
		require.NoError(t, err)
		require.NoError(t, fh.Close())
	}
	read := func(name string) string {
		fh, err := bfs.Open(name)
		require.NoError(t, err)
		b, err := io.ReadAll(fh)
		require.NoError(t, err)
		require.NoError(t, fh.Close())
		return string(b)
	}
	id := func(name string) uint64 {
		fi, err := bfs.Lstat(name)
		require.NoError(t, err)
		return fi.Sys().(*file.FileInfo).Fileid
	}

	write("dir/a", "real")
	write("dir/._a", "tags")

	// behaves like a file for the client
	fi, err := bfs.Stat("dir/._a")
	require.NoError(t, err)
	assert.Equal(t, "._a", fi.Name())
	assert.Equal(t, int64(4), fi.Size())
	assert.Equal(t, "tags", read("dir/._a"))
	assert.Greater(t, id("dir/._a"), uint64(1<<32))

	// write in the middle and truncate, as NFS WRITE and SETATTR do
	fh, err := bfs.OpenFile("dir/._a", os.O_RDWR, 0666)
	require.NoError(t, err)
	_, err = fh.Seek(6, io.SeekStart)
	require.NoError(t, err)
	_, err = fh.Write([]byte("X"))
	require.NoError(t, err)
	require.NoError(t, fh.Truncate(8))
	b := make([]byte, 3)
	_, err = fh.ReadAt(b, 5)
	require.NoError(t, err)
	assert.Equal(t, "\x00X\x00", string(b))
	require.NoError(t, fh.Close())
	assert.NoError(t, bfs.Chmod("dir/._a", 0600))
	assert.NoError(t, bfs.Chown("dir/._a", 1, 1))
	assert.NoError(t, bfs.Chtimes("dir/._a", time.Now(), time.Now()))

	// never reaches the VFS or the remote, and is not listed
	_, err = v.Stat("dir/._a")
	assert.ErrorIs(t, err, vfs.ENOENT)
	v.WaitForWriters(5 * time.Second)
	_, err = os.Stat(filepath.Join(remote, "dir", "._a"))
	assert.True(t, os.IsNotExist(err))
	_, err = os.Stat(filepath.Join(remote, "dir", "a"))
	assert.NoError(t, err, "normal files still upload")
	list, err := bfs.ReadDir("dir")
	require.NoError(t, err)
	require.Len(t, list, 1)
	assert.Equal(t, "a", list[0].Name())

	// rename, and a renamed folder takes its local files along
	require.NoError(t, bfs.Rename("dir/._a", "dir/._b"))
	_, err = bfs.Stat("dir/._a")
	assert.True(t, os.IsNotExist(err))
	require.NoError(t, bfs.Rename("dir", "moved"))
	assert.Equal(t, 8, len(read("moved/._b")))

	// a local file can not be turned into a real one
	assert.Error(t, bfs.Rename("moved/._b", "moved/plain"))

	require.NoError(t, bfs.Remove("moved/._b"))
	_, err = bfs.Stat("moved/._b")
	assert.True(t, os.IsNotExist(err))
	assert.True(t, os.IsNotExist(bfs.Remove("moved/._b")))

	// a folder whose name starts with ._ is an ordinary folder
	require.NoError(t, bfs.MkdirAll("._folder", 0777))
	fi, err = bfs.Stat("._folder")
	require.NoError(t, err)
	assert.True(t, fi.IsDir())

	// removing a folder forgets its local files
	require.NoError(t, bfs.MkdirAll("gone", 0777))
	write("gone/._x", "x")
	require.NoError(t, bfs.Remove("gone"))
	require.NoError(t, bfs.MkdirAll("gone", 0777))
	_, err = bfs.Stat("gone/._x")
	assert.True(t, os.IsNotExist(err))
}

// "._" files that are already on the drive are ordinary files: hiding them would
// make their folder look empty, so it could not be deleted.
func TestAppleDoubleAlreadyOnDrive(t *testing.T) {
	ctx := t.Context()
	remote := t.TempDir()
	require.NoError(t, os.Mkdir(filepath.Join(remote, "old"), 0777))
	for _, name := range []string{"._kept", "._gone", "._moved"} {
		require.NoError(t, os.WriteFile(filepath.Join(remote, "old", name), []byte("from another Mac"), 0666))
	}
	f, err := fs.NewFs(ctx, remote)
	require.NoError(t, err)
	opt := vfscommon.Opt
	opt.CacheMode = vfscommon.CacheModeFull
	opt.WriteBack = fs.Duration(10 * time.Millisecond)
	v := vfs.New(ctx, f, &opt)
	defer v.Shutdown()
	bfs := newFS(v)

	list, err := bfs.ReadDir("old")
	require.NoError(t, err)
	require.Len(t, list, 3)
	fh, err := bfs.Open("old/._kept")
	require.NoError(t, err)
	b, err := io.ReadAll(fh)
	require.NoError(t, err)
	require.NoError(t, fh.Close())
	assert.Equal(t, "from another Mac", string(b))

	// writing to one changes the file on the drive
	fh, err = bfs.OpenFile("old/._kept", os.O_RDWR, 0666)
	require.NoError(t, err)
	_, err = fh.Write([]byte("FROM"))
	require.NoError(t, err)
	require.NoError(t, fh.Close())

	require.NoError(t, bfs.Rename("old/._moved", "old/._there"))
	require.NoError(t, bfs.Remove("old/._gone"))
	v.WaitForWriters(5 * time.Second)
	require.Eventually(t, func() bool {
		b, err := os.ReadFile(filepath.Join(remote, "old", "._kept"))
		return err == nil && string(b) == "FROM another Mac"
	}, 5*time.Second, 50*time.Millisecond)
	_, err = os.Stat(filepath.Join(remote, "old", "._gone"))
	assert.True(t, os.IsNotExist(err))
	_, err = os.Stat(filepath.Join(remote, "old", "._there"))
	assert.NoError(t, err)

	// a local file renamed onto a real one replaces it, and stays local
	fh, err = bfs.Create("old/._new")
	require.NoError(t, err)
	_, err = fh.Write([]byte("local"))
	require.NoError(t, err)
	require.NoError(t, fh.Close())
	require.NoError(t, bfs.Rename("old/._new", "old/._there"))
	fi, err := bfs.Stat("old/._there")
	require.NoError(t, err)
	assert.Equal(t, int64(5), fi.Size())

	// with the real files deleted the folder can go
	require.NoError(t, bfs.Remove("old/._kept"))
	require.NoError(t, bfs.Remove("old"))
}

// Memory use stays bounded: the oldest local files are dropped first.
func TestAppleDoubleBounded(t *testing.T) {
	ad := newAppleDoubles()
	ad.limit = 100
	for _, name := range []string{"a/._1", "a/._2", "a/._3"} {
		h, err := ad.open(name, os.O_RDWR|os.O_CREATE)
		require.NoError(t, err)
		_, err = h.Write(make([]byte, 40))
		require.NoError(t, err)
	}
	assert.Nil(t, ad.files["a/._1"])
	assert.NotNil(t, ad.files["a/._3"])
	assert.LessOrEqual(t, ad.size, int64(100))
}
