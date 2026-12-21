package node

import "golang.org/x/sys/unix"

// markService names the socket's traffic for Apple's systems, which choose
// the Wi-Fi category from it: NET_SERVICE_TYPE_RV, "e.g. screen sharing".
func markService(fd int) {
	const soNetServiceType, responsiveVideo = 0x1116, 5
	unix.SetsockoptInt(fd, unix.SOL_SOCKET, soNetServiceType, responsiveVideo)
}
