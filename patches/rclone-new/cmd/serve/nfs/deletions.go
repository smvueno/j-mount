//go:build unix

// J-MOUNT change to rclone: note what is deleted through the mount.
//
// rclone keeps no list of deletions. With JM_DELETED_LOG set, every file or folder
// removed through this server gets one JSON line in that file. J-MOUNT reads the
// lines into its history and removes the file.

package nfs

import (
	"encoding/json"
	"os"
	"path"
	"strings"
	"sync"
	"time"

	"github.com/rclone/rclone/fs"
	"github.com/rclone/rclone/vfs"
)

type deletion struct {
	Time int64  `json:"ts"`
	Name string `json:"name"` // from the top of the mount
	Size int64  `json:"size"`
	Dir  bool   `json:"dir,omitempty"`
}

var (
	deletionsMu sync.Mutex
	// macOS renames a file that is still open to ".nfs…" instead of removing it, and
	// removes it once it is closed: new name -> the name the user knows
	stillOpen sync.Map
)

// noteRename remembers the real name of a file that is being deleted while open
func noteRename(from, to string) {
	if strings.HasPrefix(path.Base(to), ".nfs") {
		stillOpen.Store(adKey(to), adKey(from))
	}
}

// deletionOf describes the node at p. Call it while the node is still there
func deletionOf(p string, node vfs.Node) deletion {
	d := deletion{Name: adKey(p), Dir: node.IsDir()}
	if name, ok := stillOpen.Load(d.Name); ok {
		d.Name = name.(string)
	}
	if !d.Dir {
		d.Size = node.Size()
	}
	return d
}

// noteDeletion adds d to the file. The file is opened each time, so J-MOUNT can
// take it away between two deletions
func noteDeletion(d deletion) {
	log := os.Getenv("JM_DELETED_LOG")
	if log == "" {
		return
	}
	d.Time = time.Now().Unix()
	line, err := json.Marshal(d)
	if err == nil {
		deletionsMu.Lock()
		defer deletionsMu.Unlock()
		var f *os.File
		if f, err = os.OpenFile(log, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600); err == nil {
			_, err = f.Write(append(line, '\n'))
			if closeErr := f.Close(); err == nil {
				err = closeErr
			}
		}
	}
	if err != nil {
		fs.Errorf(d.Name, "can not note the deletion: %v", err)
	}
}
