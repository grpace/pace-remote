#!/usr/bin/env bash
# A private home network for trying a guest from elsewhere: a computer
# behind a real router (miniupnpd, with real NAT), and an internet with
# one other machine on it. All three live in network namespaces of their
# own, made without root: nothing here can reach this machine's network or
# its real router.
#
#   scripts/router-lab.sh up [MODE] [ipv4-only]   start it
#   scripts/router-lab.sh in home|router|world CMD...
#                                            run a command on that machine
#   scripts/router-lab.sh mappings           what the router holds open now
#   scripts/router-lab.sh down               stop it
#
# Modes (what kind of router):
#   full     UPnP, NAT-PMP and PCP (the default)
#   upnp     UPnP only
#   pmp      NAT-PMP and PCP only
#   refuse   answers, and refuses every request
#   off      a router that speaks none of them
#   cgnat    its outside address is a carrier's shared one (100.64.0.0/10)
#   double   its outside address is private: behind another router
#   v6open   speaks none of them, and its firewall lets IPv6 through
#
# The computer is 192.168.77.2 and its gateway 192.168.77.1. Give a program
# run on it PACE_TEST_GATEWAY=192.168.77.1 with PACE_STANDIN_ONLY=1:
# docs/development.md, "A Guest From Elsewhere".
#
# Unless told ipv4-only it has IPv6 as a home does: a public address on the
# computer (2a0e:77:7700:1::2) with no NAT, the router at fe80::1, and a
# firewall that drops what comes in until a pinhole is opened. Those addresses
# exist only inside the lab. Give a program PACE_TEST_GATEWAY6=fe80::1%eth0
# to let it ask this router about IPv6.
#
# Needs iproute2, nftables and miniupnpd (ROUTER_LAB_MINIUPNPD, or on Fedora
# it is unpacked from its package into target/router-lab, not installed).
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

lab="${ROUTER_LAB_DIR:-$root/target/router-lab}"
LAN_ROUTER=192.168.77.1
LAN_HOME=192.168.77.2
V6_LAN=2a0e:77:7700:1
V6_WAN=2a0e:77:7700:ff

# The lab's process, if it is running.
anchor_pid() {
  local pid
  pid="$(cat "$lab/router.pid" 2>/dev/null)" || return 1
  [ -n "$pid" ] && grep -qa _anchor "/proc/$pid/cmdline" 2>/dev/null || return 1
  echo "$pid"
}

# miniupnpd, unpacked from Fedora's package: nothing is installed.
find_miniupnpd() {
  if [ -n "${ROUTER_LAB_MINIUPNPD:-}" ]; then
    echo "$ROUTER_LAB_MINIUPNPD"
    return
  fi
  local unpacked="$lab/package"
  if [ ! -x "$unpacked/usr/bin/miniupnpd" ]; then
    command -v dnf >/dev/null || die "set ROUTER_LAB_MINIUPNPD to a miniupnpd program"
    mkdir -p "$unpacked"
    (cd "$lab" && dnf download --quiet miniupnpd --destdir "$lab") ||
      die "could not download miniupnpd"
    (cd "$unpacked" && rpm2cpio "$lab"/miniupnpd-*.rpm | cpio -idm --quiet)
  fi
  echo "$unpacked/usr/bin/miniupnpd"
}

# Runs inside the lab's namespaces: this process's network is the router's.
anchor() {
  local mode="$1" miniupnpd="$2" v6="${3:-yes}" wan world
  case "$mode" in
    cgnat) wan=100.64.7.1 world=100.64.7.44 ;;
    double) wan=10.99.0.1 world=10.99.0.44 ;;
    *) wan=11.22.33.1 world=11.22.33.44 ;;
  esac
  trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
  ip link set lo up
  unshare --net sleep infinity &
  local home_ns=$!
  unshare --net sleep infinity &
  local world_ns=$!
  sleep 0.2
  ip link add name lan0 type veth peer name eth0 netns "$home_ns"
  ip link add name wan0 type veth peer name eth0 netns "$world_ns"
  ip addr add "$LAN_ROUTER/24" dev lan0
  ip addr add "$wan/24" dev wan0
  ip link set lan0 up
  ip link set wan0 up
  nsenter --net="/proc/$home_ns/ns/net" sh -c "
    ip link set lo up; ip addr add $LAN_HOME/24 dev eth0; ip link set eth0 up
    ip route add default via $LAN_ROUTER"
  nsenter --net="/proc/$world_ns/ns/net" sh -c "
    ip link set lo up; ip addr add $world/24 dev eth0; ip link set eth0 up"
  sysctl -qw net.ipv4.ip_forward=1
  if [ "$v6" = yes ]; then
    # Addresses are set by hand, with no duplicate check, so they work at once.
    sysctl -qw net.ipv6.conf.all.forwarding=1
    ip -6 addr add fe80::1/64 dev lan0 nodad
    ip -6 addr add "$V6_LAN::1/64" dev lan0 nodad
    ip -6 addr add "$V6_WAN::1/64" dev wan0 nodad
    nsenter --net="/proc/$home_ns/ns/net" sh -c "
      ip -6 addr add $V6_LAN::2/64 dev eth0 nodad
      ip -6 route add default via fe80::1 dev eth0"
    nsenter --net="/proc/$world_ns/ns/net" sh -c "
      ip -6 addr add $V6_WAN::44/64 dev eth0 nodad
      ip -6 route add default via $V6_WAN::1 dev eth0"
  fi
  # The chains miniupnpd adds its rules to, and a plain home router's NAT.
  nft -f - <<NFT
table inet filter {
  chain forward { type filter hook forward priority 0; policy drop;
    ct state established,related accept
    iifname "lan0" accept
    $( [ "$mode" = v6open ] && echo 'meta nfproto ipv6 accept' )
    jump miniupnpd
  }
  chain miniupnpd {}
  chain prerouting { type nat hook prerouting priority -100; policy accept;
    jump prerouting_miniupnpd
  }
  chain postrouting { type nat hook postrouting priority 100; policy accept;
    jump postrouting_miniupnpd
    oifname "wan0" masquerade
  }
  chain prerouting_miniupnpd {}
  chain postrouting_miniupnpd {}
  chain input { type filter hook input priority 0; policy accept;
    $( [ "$mode" = upnp ] && echo 'udp dport 5351 drop' )
  }
}
NFT
  echo "$home_ns" >"$lab/home.pid"
  echo "$world_ns" >"$lab/world.pid"
  echo "$wan" >"$lab/outside"
  echo "$world" >"$lab/world-address"
  if [ "$mode" != off ] && [ "$mode" != v6open ]; then
    local upnp=yes pmp=yes rules="allow 1024-65535 192.168.77.0/24 1024-65535"
    [ "$mode" = upnp ] && pmp=no
    [ "$mode" = pmp ] && upnp=no
    [ "$mode" = refuse ] && rules=""
    cat >"$lab/miniupnpd.conf" <<CONF
ext_ifname=wan0
listening_ip=lan0
http_port=5000
enable_upnp=$upnp
enable_pcp_pmp=$pmp
ext_allow_private_ipv4=yes
secure_mode=yes
system_uptime=yes
notify_interval=60
clean_ruleset_interval=600
uuid=3f2a1c7e-5d4b-4e8a-9b6f-1a2b3c4d5e6f
upnp_table_name=filter
upnp_nat_table_name=filter
upnp_forward_chain=miniupnpd
upnp_nat_chain=prerouting_miniupnpd
upnp_nat_postrouting_chain=postrouting_miniupnpd
$( [ "$v6" = yes ] && echo "ipv6_disable=no" || echo "ipv6_disable=yes" )
$rules
deny 0-65535 0.0.0.0/0 0-65535
CONF
    "$miniupnpd" -f "$lab/miniupnpd.conf" -P "$lab/miniupnpd.pid" -d >"$lab/miniupnpd.log" 2>&1 &
  fi
  echo "$mode" >"$lab/ready"
  wait
}

in_machine() {
  local machine="$1" pid
  shift
  [ $# -gt 0 ] || die "name a command to run on $machine"
  anchor_pid >/dev/null || die "the lab is not running: scripts/router-lab.sh up"
  case "$machine" in
    router) pid="$(anchor_pid)" ;;
    home | world) pid="$(cat "$lab/$machine.pid")" ;;
    *) die "the machines are home, router and world" ;;
  esac
  exec nsenter --target "$pid" --user --net --preserve-credentials --keep-caps -- "$@"
}

case "${1:-}" in
  _anchor)
    shift
    anchor "$@"
    ;;
  up)
    mode="${2:-full}"
    case "$mode" in
      full | upnp | pmp | refuse | off | cgnat | double | v6open) ;;
      *) die "no mode called $mode: see the top of this script" ;;
    esac
    v6=yes
    case "${3:-}" in
      "") ;;
      ipv4-only) v6=no ;;
      *) die "the second word is ipv4-only or nothing, not ${3}" ;;
    esac
    ! anchor_pid >/dev/null || die "already running: scripts/router-lab.sh down first"
    mkdir -p "$lab"
    miniupnpd="$(find_miniupnpd)"
    rm -f "$lab/ready" "$lab"/*.pid
    setsid unshare --user --map-user="$(id -u)" --map-group="$(id -g)" --keep-caps \
      --net --fork --kill-child bash -c \
      'echo $$ >"$1/router.pid"; exec bash "$2" _anchor "$3" "$4" "$5"' _ \
      "$lab" "${BASH_SOURCE[0]}" "$mode" "$miniupnpd" "$v6" >"$lab/lab.log" 2>&1 &
    for _ in $(seq 50); do
      [ -e "$lab/ready" ] && break
      sleep 0.1
    done
    [ -e "$lab/ready" ] || {
      cat "$lab/lab.log" >&2
      die "the lab did not start"
    }
    sleep 0.5
    echo "up ($mode): computer $LAN_HOME, router $LAN_ROUTER, outside $(cat "$lab/outside"), a machine on the internet at $(cat "$lab/world-address")"
    [ "$v6" = no ] || echo "IPv6: computer $V6_LAN::2, router fe80::1, a machine on the internet at $V6_WAN::44"
    ;;
  in)
    shift
    [ $# -ge 1 ] || die "usage: scripts/router-lab.sh in home|router|world CMD..."
    in_machine "$@"
    ;;
  mappings)
    "${BASH_SOURCE[0]}" in router nft list chain inet filter prerouting_miniupnpd |
      grep -E 'dnat' || echo "the router holds nothing open on IPv4"
    "${BASH_SOURCE[0]}" in router nft list chain inet filter miniupnpd |
      grep -E '@nh,192,128' || echo "the router holds no IPv6 pinhole"
    ;;
  down)
    if pid="$(anchor_pid)"; then
      kill "$pid"
      for _ in $(seq 30); do
        anchor_pid >/dev/null || break
        sleep 0.1
      done
    fi
    rm -f "$lab/ready" "$lab"/*.pid
    echo "down"
    ;;
  *)
    usage
    ;;
esac
