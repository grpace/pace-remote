#!/usr/bin/env python3
"""The Linux lab's private network: an Ethernet hub over UDP on loopback.

Each lab machine's second network card is QEMU's UDP socket backend, which
sends every Ethernet frame as one datagram to this hub and takes frames from
it. The hub passes each frame to every other machine it has heard from (and
to the ports named on the command line, so a quiet machine still gets
broadcasts). Nothing leaves this computer: the machines see one flat LAN,
which is what lets Tailscale find a direct path between them.

    hub.py LISTEN_PORT [MACHINE_PORT...]
"""
import socket
import sys


def main() -> None:
    port = int(sys.argv[1])
    peers = {("127.0.0.1", int(p)) for p in sys.argv[2:]}
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    # A stream's bursts outran the default buffers: a fifth of the packets
    # were lost in the hub, not on the way the walk meant to measure.
    for option in (socket.SO_RCVBUF, socket.SO_SNDBUF):
        sock.setsockopt(socket.SOL_SOCKET, option, 8 << 20)
    sock.bind(("127.0.0.1", port))
    while True:
        frame, source = sock.recvfrom(65536)
        peers.add(source)
        for peer in peers:
            if peer != source:
                try:
                    sock.sendto(frame, peer)
                except OSError:
                    pass


if __name__ == "__main__":
    if sys.argv[1:2] in (["-h"], ["--help"]):
        print(__doc__)
        sys.exit(0)
    main()
