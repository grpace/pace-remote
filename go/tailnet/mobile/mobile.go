// Package tailnet is Pace Remote's built-in Tailscale node inside a phone
// or tablet app, through gomobile: the same node the desktops run as the
// program pace-tailnet (../node), started in the app's own process.
//
// The app starts it; the Rust core (crates/pace-client) then finds it by
// the node.json it leaves in the tailnet folder, and asks it for
// everything else over its control port, as on a desktop. So this is all
// there is to call.
package tailnet

import (
	"fmt"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"

	"paceremote.example/tailnet/node"
	"tailscale.com/net/netmon"
)

var (
	mu      sync.Mutex
	running = map[string]*node.Node{}
)

// Start opens the node's control port for the tailnet folder dir, once,
// or restarts it cleanly if the OS reclaimed the loopback listener (for
// example after iOS backgrounding). The node itself stays down until its
// person signs in or chose it: a phone that never did makes no contact
// with any control server.
func Start(dir string) error {
	mu.Lock()
	defer mu.Unlock()
	if n := running[dir]; n != nil {
		if n.Healthy() {
			return nil
		}
		// Its control port is shut at once; the rest of it (the tailnet
		// connection) is let go of in the background. That can wait on a
		// network that stopped answering, and the app calls Start from
		// the Rust core, which must not wait with it.
		n.Abandon()
		delete(running, dir)
	}
	// An app has no home folder in its environment, and Tailscale's code
	// looks for one (its cache, its settings): the tailnet folder, which
	// is the app's own.
	for name, sub := range map[string]string{"HOME": "", "XDG_CACHE_HOME": "cache", "XDG_CONFIG_HOME": "config"} {
		if os.Getenv(name) == "" {
			at := filepath.Join(dir, sub)
			if os.MkdirAll(at, 0o700) == nil {
				os.Setenv(name, at)
			}
		}
	}
	n, err := node.Open(dir)
	if err != nil {
		return err
	}
	running[dir] = n
	go func() {
		n.Serve()
		mu.Lock()
		if running[dir] == n {
			delete(running, dir)
		}
		mu.Unlock()
	}()
	return nil
}

// Interfaces reports the device's network interfaces from the app's side.
// Android (11 and later) does not let an app read them the way Go does,
// and the node cannot start without them; the app reads them with
// java.net.NetworkInterface, as Tailscale's own Android app does.
//
// List returns one line for each interface:
//
//	name index mtu up broadcast loopback pointToPoint multicast | addr/prefix addr/prefix
//
// with the five flags as "true" or "false".
type Interfaces interface {
	List() string
}

// UseInterfaces has the node ask the app for the device's interfaces.
// Call it once, before Start, on Android.
func UseInterfaces(from Interfaces) {
	if from == nil {
		return
	}
	netmon.RegisterInterfaceGetter(func() ([]netmon.Interface, error) {
		return parseInterfaces(from.List())
	})
}

func parseInterfaces(text string) ([]netmon.Interface, error) {
	var out []netmon.Interface
	for _, line := range strings.Split(text, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		head, addrs, _ := strings.Cut(line, "|")
		fields := strings.Fields(head)
		if len(fields) != 8 {
			return nil, fmt.Errorf("interface line %q: 8 fields before '|', not %d", line, len(fields))
		}
		index, err := strconv.Atoi(fields[1])
		if err != nil {
			return nil, fmt.Errorf("interface %s: index: %w", fields[0], err)
		}
		mtu, err := strconv.Atoi(fields[2])
		if err != nil {
			return nil, fmt.Errorf("interface %s: mtu: %w", fields[0], err)
		}
		var flags net.Flags
		for i, flag := range []net.Flags{net.FlagUp, net.FlagBroadcast, net.FlagLoopback, net.FlagPointToPoint, net.FlagMulticast} {
			on, err := strconv.ParseBool(fields[3+i])
			if err != nil {
				return nil, fmt.Errorf("interface %s: flag %d: %w", fields[0], i, err)
			}
			if on {
				flags |= flag
			}
		}
		if flags&net.FlagUp != 0 {
			flags |= net.FlagRunning
		}
		var list []net.Addr
		for _, a := range strings.Fields(addrs) {
			// An address this cannot read is left out, not the
			// whole interface with it.
			prefix, err := netip.ParsePrefix(withoutZone(a))
			if err != nil {
				continue
			}
			list = append(list, &net.IPNet{
				IP:   prefix.Addr().AsSlice(),
				Mask: net.CIDRMask(prefix.Bits(), prefix.Addr().BitLen()),
			})
		}
		out = append(out, netmon.Interface{
			Interface: &net.Interface{Index: index, MTU: mtu, Name: fields[0], Flags: flags},
			AltAddrs:  list,
		})
	}
	return out, nil
}

// withoutZone drops an IPv6 scope ("fe80::1%wlan0/64" becomes
// "fe80::1/64"), which a prefix cannot carry.
func withoutZone(s string) string {
	addr, bits, ok := strings.Cut(s, "/")
	if i := strings.IndexByte(addr, '%'); i >= 0 {
		addr = addr[:i]
	}
	if !ok {
		return addr
	}
	return addr + "/" + bits
}
