//go:build !linux && !(darwin && !ios)

package node

import (
	"errors"
	"net"
)

// peerUID has no answer here: Windows' door is a file, and a phone's app
// has no system service.
func peerUID(net.Conn) (int, error) {
	return -1, errors.New("no door by socket on this system")
}
