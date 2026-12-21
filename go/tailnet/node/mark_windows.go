package node

import (
	"context"
	"net/netip"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
	"tailscale.com/tsnet"
)

// Windows ignores the traffic class a program sets on a socket. Its
// quality-of-service API (qWAVE) marks what a socket sends to one address
// at a time, so there is a flow for each device talked to directly.
// Windows Server has the library only as a feature someone added.
var (
	qwave           = windows.NewLazySystemDLL("qwave.dll")
	qosCreateHandle = qwave.NewProc("QOSCreateHandle")
	qosCloseHandle  = qwave.NewProc("QOSCloseHandle")
	qosAddSocket    = qwave.NewProc("QOSAddSocketToFlow")
)

const (
	trafficAudioVideo = 3 // QOSTrafficTypeAudioVideo
	soType            = 0x1008
	nonAdaptive       = 2 // QOS_NON_ADAPTIVE_FLOW: no probes of Windows' own
	// Handles are multiples of 4, given out from the lowest free one.
	lastHandle = 4 * 4096
)

// flow is what one socket sends to one device.
type flow struct {
	socket windows.Handle
	to     netip.AddrPort
}

type marker struct {
	server *tsnet.Server
	qos    windows.Handle
	flows  map[flow]bool
}

func newMarker(server *tsnet.Server) *marker {
	return &marker{server: server, flows: map[flow]bool{}}
}

// close ends every flow with the handle they were made on.
func (m *marker) close() {
	if m.qos != 0 {
		qosCloseHandle.Call(uintptr(m.qos))
	}
	m.qos = 0
	clear(m.flows)
}

// mark marks what this process's sockets on port send to the devices the
// node talks to directly now.
func (m *marker) mark(port int) {
	if port == 0 || qosAddSocket.Find() != nil {
		return
	}
	lc, err := m.server.LocalClient()
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	status, err := lc.Status(ctx)
	if err != nil {
		return
	}
	wanted := map[flow]bool{}
	for socket, is4 := range socketsOn(port) {
		for _, peer := range status.Peer {
			to, err := netip.ParseAddrPort(peer.CurAddr)
			if err == nil && to.Addr().Is4() == is4 {
				wanted[flow{socket, to}] = true
			}
		}
	}
	// A flow no longer wanted, or on a socket that is gone and whose
	// number may be another's by now: all are made again.
	for f := range m.flows {
		if !wanted[f] {
			m.close()
			break
		}
	}
	if len(wanted) == 0 {
		return
	}
	if m.qos == 0 {
		version := struct{ major, minor uint16 }{1, 0}
		if ok, _, _ := qosCreateHandle.Call(uintptr(unsafe.Pointer(&version)), uintptr(unsafe.Pointer(&m.qos))); ok == 0 {
			m.qos = 0
			return
		}
	}
	for f := range wanted {
		if m.flows[f] {
			continue
		}
		// Kept whether or not it is made: one refused is not asked for
		// again every few seconds.
		m.flows[f] = true
		to := sockaddr(f.to)
		var id uint32
		qosAddSocket.Call(uintptr(m.qos), uintptr(f.socket), uintptr(unsafe.Pointer(&to)),
			trafficAudioVideo, nonAdaptive, uintptr(unsafe.Pointer(&id)))
	}
}

// socketsOn finds this process's UDP sockets on port, and whether each is
// IPv4. A number that is no socket's is refused by the first call.
func socketsOn(port int) map[windows.Handle]bool {
	found := map[windows.Handle]bool{}
	for h := windows.Handle(4); h < lastHandle; h += 4 {
		var kind int32
		size := int32(unsafe.Sizeof(kind))
		if windows.Getsockopt(h, windows.SOL_SOCKET, soType, (*byte)(unsafe.Pointer(&kind)), &size) != nil ||
			kind != windows.SOCK_DGRAM {
			continue
		}
		at, err := windows.Getsockname(h)
		if err != nil {
			continue
		}
		switch at := at.(type) {
		case *windows.SockaddrInet4:
			if at.Port == port {
				found[h] = true
			}
		case *windows.SockaddrInet6:
			if at.Port == port {
				found[h] = false
			}
		}
	}
	return found
}

// sockaddr is an address as Windows' own calls take it.
func sockaddr(to netip.AddrPort) (raw windows.RawSockaddrAny) {
	port := to.Port()<<8 | to.Port()>>8
	if to.Addr().Is4() {
		at := (*windows.RawSockaddrInet4)(unsafe.Pointer(&raw))
		at.Family, at.Port, at.Addr = windows.AF_INET, port, to.Addr().As4()
	} else {
		at := (*windows.RawSockaddrInet6)(unsafe.Pointer(&raw))
		at.Family, at.Port, at.Addr = windows.AF_INET6, port, to.Addr().As16()
	}
	return raw
}
