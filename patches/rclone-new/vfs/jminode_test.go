package vfs

import (
	"sync"
	"testing"

	"github.com/stretchr/testify/assert"
)

// J-MOUNT: no item ever gets a file id macOS keeps for itself (2-15); 1 is only for the first (the root).
func TestJMNoReservedInodes(t *testing.T) {
	old := inodeCount.Load()
	defer inodeCount.Store(old)
	inodeCount.Store(0)
	assert.Equal(t, uint64(1), newInode(), "the root keeps 1")
	assert.Equal(t, uint64(jmFirstFreeInode), newInode())
	assert.Equal(t, uint64(jmFirstFreeInode+1), newInode())
	// many at once: all unique, none reserved
	inodeCount.Store(1)
	var mu sync.Mutex
	seen := map[uint64]bool{}
	var wg sync.WaitGroup
	for w := 0; w < 8; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 1000; i++ {
				n := newInode()
				mu.Lock()
				assert.False(t, seen[n], "id %d twice", n)
				assert.GreaterOrEqual(t, n, uint64(jmFirstFreeInode))
				seen[n] = true
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	assert.Len(t, seen, 8000)
}

// A new VFS: its root is 1 (when it is the first) and the first file in it is not reserved.
func TestJMNewFileIsNotReserved(t *testing.T) {
	r, vfs := newTestVFS(t)
	_ = r
	root, err := vfs.Root()
	assert.NoError(t, err)
	f, err := vfs.Create("a.txt")
	assert.NoError(t, err)
	assert.NoError(t, f.Close())
	n, err := vfs.Stat("a.txt")
	assert.NoError(t, err)
	assert.GreaterOrEqual(t, n.Inode(), uint64(jmFirstFreeInode))
	assert.NotEqual(t, uint64(0), root.Inode())
}
