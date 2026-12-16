//go:build darwin

package nfsmount

import (
	"net"
	"strconv"
	"unsafe"

	"golang.org/x/sys/unix"
)

// jmMountSys gets the file handle of path (rclone's --nfs-mount-path) from our own NFS server and mounts it with
// mount(2): nodev and nosuid, as the mount command gives, and the source "<server>:/<comps>".
func jmMountSys(host string, port int, path, mountpoint, server string, comps []string, locallocks bool) error {
	fh, err := jmRootHandle(net.JoinHostPort(host, strconv.Itoa(port)), path)
	if err != nil {
		return err
	}
	args := jmMountArgs(server, host, port, comps, fh, locallocks)
	return unix.Mount("nfs", mountpoint, unix.MNT_NODEV|unix.MNT_NOSUID, unsafe.Pointer(&args[0]))
}
