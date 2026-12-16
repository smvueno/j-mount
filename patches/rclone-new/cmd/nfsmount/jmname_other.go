//go:build unix && !darwin

package nfsmount

import "errors"

func jmMountSys(host string, port int, path, mountpoint, server string, comps []string, locallocks bool) error {
	return errors.New("a named NFS mount exists on macOS only")
}
