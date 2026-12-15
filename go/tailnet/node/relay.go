package node

import (
	"bytes"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"time"

	"tailscale.com/tsnet"
)

// A relayed datagram, on the loopback side:
//
//	8 bytes   the relay's token
//	16 bytes  the tailnet address of the other end (IPv4 as ::ffff:a.b.c.d)
//	2 bytes   its port, big-endian
//	the rest  the datagram
//
// The same in both directions: towards the program the address is who
// sent it, towards the tailnet it is who it goes to.
const header = 8 + 16 + 2

func (n *Node) running() (*tsnet.Server, netip.Addr, error) {
	n.mu.Lock()
	server := n.server
	n.mu.Unlock()
	if server == nil {
		return nil, netip.Addr{}, errors.New("the built-in node is not running")
	}
	ip4, _ := server.TailscaleIPs()
	if !ip4.IsValid() {
		return nil, netip.Addr{}, errors.New("the built-in node is not signed in to a tailnet yet")
	}
	return server, ip4, nil
}

// udp opens a UDP port on the node's tailnet address and relays it to the
// program's own loopback socket, `req.Peer`. Each end's loopback socket is
// connected to the other, so the kernel drops a datagram from anywhere
// else, and every datagram carries the relay's token besides.
func (n *Node) udp(req request) (response, func(), error) {
	server, ip4, err := n.running()
	if err != nil {
		return response{}, nil, err
	}
	peer, err := netip.ParseAddrPort(req.Peer)
	if err != nil || !peer.Addr().IsLoopback() {
		return response{}, nil, fmt.Errorf("a relay goes to a loopback address, not %q", req.Peer)
	}
	if req.Port < 0 || req.Port > 65535 {
		return response{}, nil, fmt.Errorf("%d is not a port", req.Port)
	}
	pc, err := server.ListenPacket("udp4", netip.AddrPortFrom(ip4, uint16(req.Port)).String())
	if err != nil {
		return response{}, nil, err
	}
	lo, err := net.DialUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)}, net.UDPAddrFromAddrPort(peer))
	if err != nil {
		pc.Close()
		return response{}, nil, err
	}
	// Room for a burst of video either way.
	lo.SetReadBuffer(8 << 20)
	lo.SetWriteBuffer(8 << 20)
	tokenHex, err := secret(8)
	if err != nil {
		pc.Close()
		lo.Close()
		return response{}, nil, err
	}
	token, _ := hex.DecodeString(tokenHex)
	stop := func() {
		pc.Close()
		lo.Close()
	}

	// From the tailnet to the program.
	go func() {
		defer stop()
		buf := make([]byte, header+65535)
		copy(buf, token)
		for {
			size, from, err := pc.ReadFrom(buf[header:])
			if err != nil {
				return
			}
			addr, ok := from.(*net.UDPAddr)
			if !ok {
				continue
			}
			ap := addr.AddrPort()
			a16 := ap.Addr().As16()
			copy(buf[8:24], a16[:])
			binary.BigEndian.PutUint16(buf[24:26], ap.Port())
			// A full socket drops the datagram, as any network would.
			lo.Write(buf[:header+size])
		}
	}()
	// From the program to the tailnet.
	go func() {
		defer stop()
		buf := make([]byte, header+65535)
		var last netip.AddrPort
		var to *net.UDPAddr
		for {
			size, err := lo.Read(buf)
			if err != nil {
				// A program that is not listening at this moment
				// shows as a refusal here, which is not the end:
				// the relay ends when the program lets go of it.
				if errors.Is(err, net.ErrClosed) {
					return
				}
				time.Sleep(10 * time.Millisecond)
				continue
			}
			if size < header || !bytes.Equal(buf[:8], token) {
				continue
			}
			dest := netip.AddrPortFrom(
				netip.AddrFrom16([16]byte(buf[8:24])).Unmap(),
				binary.BigEndian.Uint16(buf[24:26]),
			)
			if dest != last {
				last, to = dest, net.UDPAddrFromAddrPort(dest)
			}
			pc.WriteTo(buf[header:size], to)
		}
	}()

	local := pc.LocalAddr().String()
	return response{Relay: lo.LocalAddr().String(), Token: tokenHex, Addr: local}, stop, nil
}

// tcp listens on a TCP port of the node's tailnet address and hands each
// connection to the program's own listener at `req.To`, on loopback, after
// one line that says who is calling:
//
//	PACE-RELAY <token> <ip:port>\n
//
// The token is the program's, so its listener takes that line from this
// node only.
func (n *Node) tcp(req request) (response, func(), error) {
	server, ip4, err := n.running()
	if err != nil {
		return response{}, nil, err
	}
	to, err := netip.ParseAddrPort(req.To)
	if err != nil || !to.Addr().IsLoopback() {
		return response{}, nil, fmt.Errorf("connections are handed to a loopback address, not %q", req.To)
	}
	if req.Port <= 0 || req.Port > 65535 || req.Token == "" {
		return response{}, nil, errors.New("a port and a token are needed")
	}
	ln, err := server.Listen("tcp4", netip.AddrPortFrom(ip4, uint16(req.Port)).String())
	if err != nil {
		return response{}, nil, err
	}
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			go hand(conn, to.String(), req.Token)
		}
	}()
	return response{Addr: netip.AddrPortFrom(ip4, uint16(req.Port)).String()}, func() { ln.Close() }, nil
}

func hand(from net.Conn, to, token string) {
	defer from.Close()
	out, err := net.DialTimeout("tcp4", to, 5*time.Second)
	if err != nil {
		return
	}
	defer out.Close()
	if _, err := fmt.Fprintf(out, "PACE-RELAY %s %s\n", token, from.RemoteAddr()); err != nil {
		return
	}
	done := make(chan struct{}, 2)
	pipe := func(dst, src net.Conn) {
		io.Copy(dst, src)
		// One side finishing ends that direction only, as on a
		// connection with nothing in between.
		if half, ok := dst.(interface{ CloseWrite() error }); ok {
			half.CloseWrite()
		} else {
			dst.Close()
		}
		done <- struct{}{}
	}
	go pipe(out, from)
	go pipe(from, out)
	<-done
	<-done
}
