package node

import (
	"context"
	"time"

	"tailscale.com/tsnet"
)

// How often the node's sockets are looked at again: Tailscale opens new
// ones when the network changes, without a word to anyone.
const markEvery = 10 * time.Second

// keepMarked marks what the node sends as interactive video, so that Wi-Fi
// carries it ahead of bulk traffic, until ctx ends. The mark is the one
// Pace Remote's own sockets use (crates/pace-network/src/mark.rs, which says
// why it is that one). It has to be set here: what crosses the network is
// Tailscale's packet, and nothing of the packet inside it shows.
//
// Everything the node sends is marked, as everything it carries is Pace
// Remote's. SSH and its file transfers are in the same tunnel to the same
// device, so here they are marked with the stream.
//
// Tailscale has no setting for this and no hook on its sockets, so they
// are found by the port they are on. Failing that, packets go unmarked.
// On a network that drops marked ones, Tailscale finds that a direct path
// does not answer and goes through its relay, over TCP, which is not
// marked.
func keepMarked(ctx context.Context, server *tsnet.Server) {
	conn, ok := server.Sys().MagicSock.GetOK()
	if !ok {
		return
	}
	m := newMarker(server)
	defer m.close()
	tick := time.NewTicker(markEvery)
	defer tick.Stop()
	for {
		m.mark(int(conn.LocalPort()))
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
	}
}
