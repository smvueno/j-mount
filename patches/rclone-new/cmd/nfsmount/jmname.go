//go:build unix

// J-MOUNT: a named NFS mount (docs/rclone-build.md in the J-MOUNT repo).
//
// rclone mounts with `mount localhost:/ <dir>`, so every rclone NFS drive on a Mac has the same source, "localhost:/".
// Finder takes a volume's identity from that source (its remount URL is nfs://localhost/), so with several drives
// sidebar favourites mix them up, show the wrong icon or point at another drive. When JM_NFS_MNTFROM is set
// ("<server>:/<path>", J-MOUNT uses "J-MOUNT:/<drive name>"), the drive is mounted with mount(2) directly instead (as
// other Mac apps that serve NFS locally do) and that becomes its source: Finder then lists one server under Locations
// with each drive in it, and every drive has its own identity (nfs://J-MOUNT/<drive name>). The path is only a name:
// what is mounted is still the top of what rclone serves (--nfs-mount-path). If anything fails, one line is logged and
// the usual mount command runs, so a drive always mounts.

package nfsmount

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"strconv"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/rclone/rclone/cmd/mountlib"
	"github.com/rclone/rclone/fs"
)

const (
	jmFromEnv = "JM_NFS_MNTFROM"
	jmFailEnv = "JM_NFS_NAMED_FAIL" // tests only: "1" makes the named mount fail, to prove the fallback
	// f_mntfromname of the classic statfs is 90 bytes (MNAMELEN). "<server>:/<path>" and its NUL stay within it.
	jmMntFromMax = 90
)

// jmMountOr mounts by name when JM_NFS_MNTFROM is set and the platform and options allow it, else (or when that
// fails) runs fallback, the usual mount command. Returns what fallback returns, or nil, nil after a named mount.
func jmMountOr(addr, mountpoint string, opt *mountlib.Options, fallback func() ([]byte, error)) ([]byte, error) {
	from := os.Getenv(jmFromEnv)
	if from == "" {
		return fallback()
	}
	shown, err := jmNamedMount(addr, mountpoint, from, opt)
	if err == nil {
		fs.Infof(nil, "J-MOUNT: mounted %q as %q", mountpoint, shown)
		return nil, nil
	}
	fs.Logf(nil, "J-MOUNT: named NFS mount failed, using the mount command instead: %v", err)
	return fallback()
}

// jmNamedMount returns the source the drive got ("<server>:/<path>").
func jmNamedMount(addr, mountpoint, from string, opt *mountlib.Options) (string, error) {
	if os.Getenv(jmFailEnv) == "1" {
		return "", errors.New(jmFailEnv + " is set")
	}
	if sudo {
		return "", errors.New("not with --sudo")
	}
	if len(opt.ExtraFlags) > 0 {
		return "", fmt.Errorf("mount flags %q are only known to the mount command", opt.ExtraFlags)
	}
	locallocks := false
	for _, o := range opt.ExtraOptions {
		for _, p := range strings.Split(o, ",") {
			switch strings.TrimSpace(p) {
			case "":
			case "locallocks":
				locallocks = true
			default:
				return "", fmt.Errorf("mount option %q is only known to the mount command", p)
			}
		}
	}
	host, portS, err := net.SplitHostPort(addr)
	if err != nil {
		return "", err
	}
	port, err := strconv.Atoi(portS)
	if err != nil {
		return "", err
	}
	server, comps := jmMntFrom(from)
	if server == "" {
		return "", fmt.Errorf("no usable server name in %s=%q", jmFromEnv, from)
	}
	return server + ":/" + strings.Join(comps, "/"), jmMountSys(host, port, mountPath, mountpoint, server, comps, locallocks)
}

// jmMntFrom splits "<server>:/<path>" (at the first ':') and makes both parts safe. The server name: no '/', '@', '['
// or ']' (they mean something in the nfs:// URL macOS builds from it). Path parts: no ':'. Both: no control
// characters. Spaces, Japanese (also decomposed, NFD) and the rest stay as they are. "<server>:/<path>" is kept within
// MNAMELEN: the last path part is cut on a whole character (never between a letter and its accent) and ends with "…".
// An empty server, or one too long to leave room for any path, gives "".
func jmMntFrom(from string) (string, []string) {
	clean := func(s string, bad string) string {
		return strings.Map(func(r rune) rune {
			switch {
			case strings.ContainsRune(bad, r):
				if r == '[' {
					return '('
				}
				if r == ']' {
					return ')'
				}
				return '-'
			case r < 0x20 || r == 0x7f || r == utf8.RuneError:
				return -1
			}
			return r
		}, s)
	}
	srv, path, _ := strings.Cut(from, ":")
	srv = strings.TrimSpace(clean(srv, "/@[]"))
	var comps []string
	for _, c := range strings.Split(path, "/") {
		if c = clean(c, ":"); strings.TrimSpace(c) != "" {
			comps = append(comps, c)
		}
	}
	room := jmMntFromMax - 1 - len(srv+":/") // bytes left for the path
	if srv == "" || room < 8 {
		return "", nil
	}
	for len(comps) > 0 && len(strings.Join(comps, "/")) > room {
		last := comps[len(comps)-1]
		over := len(strings.Join(comps, "/")) - room
		const ell = "…"
		keep := len(last) - over - len(ell)
		if keep <= 0 {
			comps = comps[:len(comps)-1] // the last part does not fit at all: leave it out
			continue
		}
		for keep > 0 && (!utf8.RuneStart(last[keep]) || jmIsMark(last[keep:])) {
			keep--
		}
		comps[len(comps)-1] = last[:keep] + ell
		break
	}
	return srv, comps
}

// jmIsMark: does s start with a combining mark (an accent or a dakuten of a decomposed letter)?
func jmIsMark(s string) bool {
	r, _ := utf8.DecodeRuneInString(s)
	return unicode.Is(unicode.Mn, r)
}

// xdr writer for the few types the mount arguments and the MOUNT call need
type jmXDR struct{ bytes.Buffer }

func (x *jmXDR) u32(v uint32) { _ = binary.Write(&x.Buffer, binary.BigEndian, v) }
func (x *jmXDR) opaque(b []byte) {
	x.u32(uint32(len(b)))
	x.Write(b)
	if n := len(b) % 4; n != 0 {
		x.Write(make([]byte, 4-n))
	}
}
func (x *jmXDR) str(s string) { x.opaque([]byte(s)) }

// NFS mount attributes and flags, from <nfs/nfs.h>
const (
	jmArgsVersionXDR  = 88
	jmXDRArgsVersion0 = 0
	jmMattrFlags      = 0
	jmMattrNFSVersion = 1
	jmMattrLockMode   = 11
	jmMattrSocketType = 14
	jmMattrNFSPort    = 15
	jmMattrMountPort  = 16
	jmMattrFH         = 20
	jmMattrLocations  = 21
	jmMflagCallUmnt   = 5
	jmLockModeLocal   = 2
)

// jmMountArgs builds the XDR mount arguments (NFS_ARGSVERSION_XDR) for an NFSv3 server on host:port over TCP. It
// passes what `mount -o port=…,mountport=…,tcp[,locallocks] localhost:/ <dir>` passes on macOS 15 (nfsstat -m,
// "Original mount options": tcp, port, mountport, locallocks, one location) and leaves the rest to the kernel's
// defaults, as that does. Added: the root file handle and NFS version 3 (the kernel cannot ask for them itself when
// it is given the handle), and "call UMNT on unmount" (the kernel sets it when it does the MOUNT call itself; rclone
// ends when it sees UMNT). The server name is the only difference.
func jmMountArgs(server, host string, port int, comps []string, fh []byte, locallocks bool) []byte {
	var bitmap [2]uint32
	set := func(b uint) { bitmap[b/32] |= 1 << (b % 32) }
	for _, b := range []uint{jmMattrFlags, jmMattrNFSVersion, jmMattrSocketType, jmMattrNFSPort, jmMattrMountPort,
		jmMattrFH, jmMattrLocations} {
		set(b)
	}
	if locallocks {
		set(jmMattrLockMode)
	}
	var a jmXDR // attributes, in bit order
	a.u32(1)
	a.u32(1 << jmMflagCallUmnt) // mask: only this flag is given
	a.u32(1)
	a.u32(1 << jmMflagCallUmnt)
	a.u32(3) // NFS version
	if locallocks {
		a.u32(jmLockModeLocal)
	}
	if strings.Contains(host, ":") {
		a.str("tcp6")
	} else {
		a.str("tcp4")
	}
	a.u32(uint32(port)) // NFS
	a.u32(uint32(port)) // MOUNT
	a.opaque(fh)
	a.u32(1) // locations
	a.u32(1) // servers
	a.str(server)
	a.u32(1) // addresses
	a.str(host)
	a.u32(0)                  // server info
	a.u32(uint32(len(comps))) // the path macOS shows after "<server>:/"
	for _, c := range comps {
		a.str(c)
	}
	a.u32(0) // location info

	var x jmXDR
	x.u32(jmArgsVersionXDR)
	x.u32(0) // total length, set below
	x.u32(jmXDRArgsVersion0)
	x.u32(uint32(len(bitmap)))
	for _, b := range bitmap {
		x.u32(b)
	}
	x.opaque(a.Bytes()) // length + attributes (a multiple of 4 already)
	out := x.Bytes()
	binary.BigEndian.PutUint32(out[4:], uint32(len(out)))
	return out
}

// jmRootHandle asks the MOUNT service (v3, over TCP) on addr for the file handle of path.
func jmRootHandle(addr, path string) ([]byte, error) {
	c, err := net.DialTimeout("tcp", addr, 10*time.Second)
	if err != nil {
		return nil, err
	}
	defer func() { _ = c.Close() }()
	_ = c.SetDeadline(time.Now().Add(10 * time.Second))
	var m jmXDR
	m.u32(0) // record mark, set below
	xid := uint32(time.Now().UnixNano())
	for _, v := range []uint32{xid, 0 /* CALL */, 2 /* RPC v2 */, 100005 /* MOUNT */, 3, 1 /* MNT */, 0, 0 /* cred AUTH_NULL */, 0, 0 /* verf */} {
		m.u32(v)
	}
	m.str(path)
	b := m.Bytes()
	binary.BigEndian.PutUint32(b, 0x80000000|uint32(len(b)-4))
	if _, err := c.Write(b); err != nil {
		return nil, err
	}
	var rec []byte
	for last := false; !last; {
		var mark [4]byte
		if _, err := io.ReadFull(c, mark[:]); err != nil {
			return nil, err
		}
		n := binary.BigEndian.Uint32(mark[:])
		last = n&0x80000000 != 0
		n &= 0x7fffffff
		if n > 1<<16 || len(rec)+int(n) > 1<<16 {
			return nil, errors.New("MOUNT reply too long")
		}
		frag := make([]byte, n)
		if _, err := io.ReadFull(c, frag); err != nil {
			return nil, err
		}
		rec = append(rec, frag...)
	}
	return jmParseMntReply(rec, xid)
}

// jmParseMntReply reads a MOUNT v3 MNT reply (one RPC record without its mark) and returns the file handle.
func jmParseMntReply(rec []byte, xid uint32) ([]byte, error) {
	r := bytes.NewReader(rec)
	u := func() (uint32, error) {
		var v uint32
		err := binary.Read(r, binary.BigEndian, &v)
		return v, err
	}
	var w [5]uint32 // xid, REPLY, MSG_ACCEPTED, verf flavor, verf length
	for i := range w {
		v, err := u()
		if err != nil {
			return nil, errors.New("MOUNT reply too short")
		}
		w[i] = v
	}
	if w[0] != xid || w[1] != 1 || w[2] != 0 {
		return nil, fmt.Errorf("MOUNT call refused (xid %d, type %d, state %d)", w[0], w[1], w[2])
	}
	if _, err := r.Seek(int64((w[4]+3)&^3), io.SeekCurrent); err != nil || w[4] > 400 {
		return nil, errors.New("MOUNT reply: bad verifier")
	}
	acc, err1 := u()
	st, err2 := u()
	n, err3 := u()
	if err := errors.Join(err1, err2, err3); err != nil {
		return nil, errors.New("MOUNT reply too short")
	}
	if acc != 0 {
		return nil, fmt.Errorf("MOUNT call not accepted (%d)", acc)
	}
	if st != 0 {
		return nil, fmt.Errorf("MOUNT refused %q (status %d)", mountPath, st)
	}
	if n == 0 || n > 64 || int(n) > r.Len() {
		return nil, fmt.Errorf("MOUNT reply: bad file handle length %d", n)
	}
	fh := make([]byte, n)
	_, _ = io.ReadFull(r, fh)
	return fh, nil
}
