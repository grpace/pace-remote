//go:build unix

package node

import (
	"golang.org/x/sys/unix"
	"tailscale.com/tsnet"
)

// CS4, above the two bits that are ECN's.
const markClass = 32 << 2

// How far file descriptors are looked at: past what a node or a phone's app
// has open, and well under a millisecond's work.
const lastFD = 1024

type marker struct{}

func newMarker(*tsnet.Server) *marker { return &marker{} }

func (*marker) close() {}

// mark marks every UDP socket of this process on port. In a phone's app
// the process is the app's, so a socket on another port is left alone.
func (*marker) mark(port int) {
	if port == 0 {
		return
	}
	for fd := 3; fd < lastFD; fd++ {
		if kind, err := unix.GetsockoptInt(fd, unix.SOL_SOCKET, unix.SO_TYPE); err != nil || kind != unix.SOCK_DGRAM {
			continue
		}
		at, err := unix.Getsockname(fd)
		if err != nil {
			continue
		}
		switch at := at.(type) {
		case *unix.SockaddrInet4:
			if at.Port == port {
				unix.SetsockoptInt(fd, unix.IPPROTO_IP, unix.IP_TOS, markClass)
				markService(fd)
			}
		case *unix.SockaddrInet6:
			if at.Port == port {
				unix.SetsockoptInt(fd, unix.IPPROTO_IPV6, unix.IPV6_TCLASS, markClass)
				markService(fd)
			}
		}
	}
}
