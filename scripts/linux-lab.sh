#!/usr/bin/env bash
# The Linux lab: stock desktop Linux machines in virtual machines, joined by
# a private tailnet, for walking Pace Remote the way a stranger would.
#
#   scripts/linux-lab.sh fetch fedora45|ubuntu2604|headscale
#                         download an installer or the control server from
#                         its official place, and check its signature or sum
#   scripts/linux-lab.sh base fedora45|ubuntu2604
#                         install the distribution as it ships into a base
#                         image, unattended (10 to 20 minutes, once)
#   scripts/linux-lab.sh create NAME [BASE]
#                         a new machine from a base (fedora45 by default): a
#                         copy-on-write disk over it, so it takes seconds
#   scripts/linux-lab.sh up [NAME...]      start the network and the machines
#   scripts/linux-lab.sh down              shut every lab machine down, stop the network
#   scripts/linux-lab.sh tailnet NAME      put a machine on the lab's tailnet
#   scripts/linux-lab.sh ssh NAME [CMD...] a shell or a command on it, as its user
#   scripts/linux-lab.sh copy NAME FILE... copy files to its user's home
#   scripts/linux-lab.sh shot NAME FILE    a screenshot of its screen (PNG)
#   scripts/linux-lab.sh login NAME        sign in at its login screen, as a person would
#   scripts/linux-lab.sh click|move|drag|scroll|type|key NAME ...
#                         the pointer and keyboard (scripts/lab/input.py)
#   scripts/linux-lab.sh snap NAME TAG     keep the machine's disk as it is now
#   scripts/linux-lab.sh revert NAME TAG   go back to it
#   scripts/linux-lab.sh forget NAME       delete the machine and its disk
#   scripts/linux-lab.sh status
#
# Everything lives in PACE_LAB (default ~/.local/share/pace-remote-lab), not
# in the checkout, so it outlives a worktree: installers, disk images, the
# control server's state, and secrets/ (the lab user's password, the lab's
# SSH key and the tailnet's pre-auth key, all mode 600).
#
# How it is built (docs/development.md, "Stock Desktops in Virtual
# Machines"): libvirt's qemu:///session, no root. Each machine has two
# network cards: passt, for the internet and for reaching the control
# server on this computer's loopback through the machine's default gateway
# (known in the machines as control.example); and a private LAN, a UDP hub
# on loopback (scripts/lab/hub.py), where Tailscale finds a direct path
# between them. The tailnet's control server is headscale, run as you on
# loopback. No machine has a window here: each one's screen is a VNC
# socket in libvirt's own folder, there is no sound device shared with this
# computer and no clipboard sharing. Ports: 48400-48402 headscale, 48410 the
# hub, 48420+N SSH to machine N, 48430+N its end of the LAN.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"

lab="${PACE_LAB:-$HOME/.local/share/pace-remote-lab}"
export LIBVIRT_DEFAULT_URI=qemu:///session
user=alex
memory_mib="${LAB_MEMORY_MIB:-6144}"
cpus="${LAB_CPUS:-4}"
headscale_version=0.29.7
fedora_release=45 fedora_build=1.4
ubuntu_release=26.04

dom() { echo "pace-lab-$1"; }
index_of() { cat "$lab/machines/$1/index" 2>/dev/null || die "no machine called $1 (scripts/linux-lab.sh create $1)"; }
ssh_port() { echo $((48420 + $(index_of "$1"))); }
ssh_opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR
          -o ConnectTimeout=5 -o ServerAliveInterval=15)
lab_ssh() {
  local name="$1"; shift
  ssh "${ssh_opts[@]}" -i "$lab/secrets/id_ed25519" -p "$(ssh_port "$name")" "$user@127.0.0.1" "$@"
}
running() { [ "$(virsh domstate "$(dom "$1")" 2>/dev/null)" = running ]; }
pid_alive() { [ -f "$1" ] && kill -0 "$(cat "$1")" 2>/dev/null; }

mkdir -p "$lab"/{iso,images,machines,run,logs,secrets,headscale}
chmod 700 "$lab/secrets"

secrets() {
  [ -f "$lab/secrets/user-password" ] || (umask 077; head -c 12 /dev/urandom | base64 | tr -d '/+=' > "$lab/secrets/user-password")
  [ -f "$lab/secrets/id_ed25519" ] || ssh-keygen -q -t ed25519 -N '' -C pace-lab -f "$lab/secrets/id_ed25519"
}

# --- Downloads -----------------------------------------------------------------

fetch() {
  case "$1" in
    fedora45)
      local base="https://dl.fedoraproject.org/pub/fedora/linux/releases/$fedora_release/Everything/x86_64/iso"
      local sums="Fedora-Everything-$fedora_release-$fedora_build-x86_64-CHECKSUM"
      local iso="Fedora-Everything-netinst-x86_64-$fedora_release-$fedora_build.iso"
      cd "$lab/iso"
      curl -sSfL -o fedora.gpg https://fedoraproject.org/fedora.gpg
      curl -sSfLO "$base/$sums"
      gpgv --keyring ./fedora.gpg "$sums"
      [ -f "$iso" ] || curl -fL --progress-bar -O "$base/$iso"
      sha256sum -c --ignore-missing "$sums" 2>/dev/null | grep -q "$iso: OK" || die "$iso does not match Fedora's signed checksum"
      echo "$lab/iso/$iso: matches Fedora's signed checksum" ;;
    ubuntu2604)
      local base="https://releases.ubuntu.com/$ubuntu_release"
      cd "$lab/iso"
      curl -sSfLO "$base/SHA256SUMS" && curl -sSfLO "$base/SHA256SUMS.gpg"
      # Ubuntu's CD image signing key, by its full fingerprint.
      curl -sSf "https://keyserver.ubuntu.com/pks/lookup?op=get&search=0x843938DF228D22F7B3742BC0D94AA3F0EFE21092" \
        | gpg --dearmor > ubuntu-cdimage.gpg
      gpgv --keyring ./ubuntu-cdimage.gpg SHA256SUMS.gpg SHA256SUMS
      local iso; iso="$(grep -o 'ubuntu-[0-9.]*-desktop-amd64.iso' SHA256SUMS | sort -V | tail -1)"
      [ -f "$iso" ] || curl -fL --progress-bar -O "$base/$iso"
      sha256sum -c --ignore-missing SHA256SUMS 2>/dev/null | grep -q "$iso: OK" || die "$iso does not match Ubuntu's signed checksum"
      ln -sf "$iso" ubuntu-desktop.iso
      echo "$lab/iso/$iso: matches Ubuntu's signed checksum" ;;
    headscale)
      local dir="$lab/headscale/bin" file="headscale_${headscale_version}_linux_amd64"
      mkdir -p "$dir" && cd "$dir"
      local url="https://github.com/juanfont/headscale/releases/download/v$headscale_version"
      [ -f "$file" ] || curl -sSfLO "$url/$file"
      curl -sSfL -o checksums.txt "$url/checksums.txt"
      grep " $file\$" checksums.txt | sha256sum -c >/dev/null || die "$file does not match the release's checksums"
      chmod +x "$file" && ln -sf "$file" headscale
      echo "$dir/headscale: headscale $headscale_version, checksum matches" ;;
    *) die "fetch fedora45, ubuntu2604 or headscale" ;;
  esac
}

# --- Base images ---------------------------------------------------------------

# An install that ended without its last step's mark on the serial console
# (an answer file the installer refused, a download that failed) leaves no
# base behind.
installed() {
  if ! grep -q PACE-LAB-INSTALLED "$lab/logs/$1-base-install.log" 2>/dev/null; then
    rm -f "$lab/images/$1-base.qcow2"
    die "the $1 install did not finish: see $lab/logs/$1-base-install.log"
  fi
  chmod a-w "$lab/images/$1-base.qcow2"
  echo "Installed $lab/images/$1-base.qcow2"
}

base() {
  secrets
  local hash key; hash="$(openssl passwd -6 -stdin < "$lab/secrets/user-password")"
  key="$(cat "$lab/secrets/id_ed25519.pub")"
  case "$1" in
    fedora45)
      rm -f "$lab/logs/fedora45-base-install.log"
      local iso="$lab/iso/Fedora-Everything-netinst-x86_64-$fedora_release-$fedora_build.iso" ks="$lab/run/fedora45.ks"
      [ -f "$iso" ] || fetch fedora45
      (umask 077; sed -e "s|@RELEASE@|$fedora_release|g" -e "s|@USER@|$user|g" -e "s|@GECOS@|Alex|g" \
        -e "s|@PASSWORD_HASH@|$hash|" -e "s|@SSH_KEY@|$key|" "$root/scripts/lab/fedora-workstation.ks" > "$ks")
      virt-install --name "$(dom base-fedora45)" --memory "$memory_mib" --vcpus "$cpus" --cpu host-passthrough \
        --osinfo fedora-unknown --disk "path=$lab/images/fedora45-base.qcow2,size=40,format=qcow2,bus=virtio" \
        --location "$iso" --initrd-inject "$ks" \
        --extra-args "inst.ks=file:/fedora45.ks inst.text console=ttyS0,115200" \
        --network passt,model=virtio --graphics none --serial "file,path=$lab/logs/fedora45-base-install.log" \
        --sound none --noautoconsole --wait -1 --transient
      rm -f "$ks"
      installed fedora45 ;;
    ubuntu2604)
      rm -f "$lab/logs/ubuntu2604-base-install.log"
      local iso="$lab/iso/ubuntu-desktop.iso" seed="$lab/run/ubuntu-seed"
      [ -f "$iso" ] || fetch ubuntu2604
      rm -rf "$seed" && mkdir -p "$seed"
      (umask 077; sed -e "s|@USER@|$user|g" -e "s|@GECOS@|Alex|g" -e "s|@PASSWORD_HASH@|$hash|" \
        -e "s|@SSH_KEY@|$key|" "$root/scripts/lab/ubuntu-autoinstall.yaml" > "$seed/user-data")
      echo "instance-id: pace-lab-ubuntu" > "$seed/meta-data"
      xorriso -as mkisofs -quiet -V CIDATA -J -r -o "$lab/run/ubuntu-seed.iso" "$seed"
      rm -rf "$seed"
      virt-install --name "$(dom base-ubuntu2604)" --memory "$memory_mib" --vcpus "$cpus" --cpu host-passthrough \
        --osinfo ubuntu24.04 --disk "path=$lab/images/ubuntu2604-base.qcow2,size=40,format=qcow2,bus=virtio" \
        --location "$iso,kernel=casper/vmlinuz,initrd=casper/initrd" \
        --disk "path=$lab/run/ubuntu-seed.iso,device=cdrom" \
        --extra-args "autoinstall ds=nocloud console=ttyS0,115200" \
        --network passt,model=virtio --graphics vnc,listen=none --serial "file,path=$lab/logs/ubuntu2604-base-install.log" \
        --sound none --noautoconsole --wait -1 --transient
      rm -f "$lab/run/ubuntu-seed.iso"
      installed ubuntu2604 ;;
    *) die "base fedora45 or ubuntu2604" ;;
  esac
}

# --- Machines ------------------------------------------------------------------

create() {
  local name="$1" from="${2:-fedora45}"
  [[ "$name" =~ ^[a-z][a-z0-9-]{0,30}$ ]] || die "a machine's name is lower case letters, digits and dashes"
  [ -d "$lab/machines/$name" ] && die "$name exists (forget it first)"
  [ -f "$lab/images/$from-base.qcow2" ] || die "no base $from (scripts/linux-lab.sh base $from)"
  local i=1
  while grep -qx "$i" "$lab"/machines/*/index 2>/dev/null; do i=$((i + 1)); done
  [ "$i" -le 9 ] || die "the lab has room for nine machines"
  mkdir -p "$lab/machines/$name"
  echo "$i" > "$lab/machines/$name/index"
  echo "$from" > "$lab/machines/$name/base"
  local disk="$lab/images/$name.qcow2"
  qemu-img create -q -f qcow2 -F qcow2 -b "$lab/images/$from-base.qcow2" "$disk"
  local mac; mac="$(printf '52:54:00:1a:b0:%02x' "$i")"
  local lanmac; lanmac="$(printf '52:54:00:1a:b1:%02x' "$i")"
  cat > "$lab/machines/$name/domain.xml" <<EOF
<domain type='kvm'>
  <name>$(dom "$name")</name>
  <memory unit='MiB'>$memory_mib</memory>
  <vcpu>$cpus</vcpu>
  <os><type arch='x86_64' machine='q35'>hvm</type><boot dev='hd'/></os>
  <features><acpi/><apic/></features>
  <cpu mode='host-passthrough'/>
  <clock offset='utc'/>
  <devices>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2' discard='unmap'/>
      <source file='$disk'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <interface type='user'>
      <backend type='passt'/>
      <mac address='$mac'/>
      <model type='virtio'/>
      <portForward proto='tcp' address='127.0.0.1'>
        <range start='$((48420 + i))' to='22'/>
      </portForward>
    </interface>
    <interface type='udp'>
      <mac address='$lanmac'/>
      <source address='127.0.0.1' port='48410'>
        <local address='127.0.0.1' port='$((48430 + i))'/>
      </source>
      <model type='virtio'/>
    </interface>
    <graphics type='vnc'><listen type='socket'/></graphics>
    <video><model type='virtio' heads='1'/></video>
    <input type='tablet' bus='usb'/>
    <input type='keyboard' bus='usb'/>
    <sound model='ich9'><audio id='1'/></sound>
    <audio id='1' type='none'/>
    <serial type='file'><source path='$lab/logs/$name-console.log'/></serial>
    <channel type='unix'><target type='virtio' name='org.qemu.guest_agent.0'/></channel>
    <rng model='virtio'><backend model='random'>/dev/urandom</backend></rng>
  </devices>
</domain>
EOF
  virsh define "$lab/machines/$name/domain.xml" >/dev/null
  echo "Made $name (machine $i, from $from): ssh on 127.0.0.1:$((48420 + i)), LAN address 10.77.0.$((10 + i))"
  echo "Its first start gives it its own identity: scripts/linux-lab.sh up $name"
}

# The first boot of a machine made from a base: its own host name, machine ID
# and SSH host keys, and its address on the private LAN.
first_boot() {
  local name="$1" i; i="$(index_of "$name")"
  [ -f "$lab/machines/$name/identity" ] && return 0
  lab_ssh "$name" sudo bash -s -- "$name" "$i" <<'EOF'
set -e
name="$1" i="$2"
hostnamectl set-hostname "$name"
rm -f /etc/machine-id /var/lib/dbus/machine-id
systemd-machine-id-setup >/dev/null
ls /etc/ssh/ssh_host_*_key >/dev/null 2>&1 || ssh-keygen -A
lan="$(ip -o link | awk -F': ' '/52:54:00:1a:b1/ {print $2}' | head -1)"
[ -n "$lan" ] || lan="$(ip -br link | awk '$1 != "lo" {print $1}' | sed -n 2p)"
nmcli -t -f NAME connection show | grep -qx lab-lan && nmcli connection delete lab-lan >/dev/null
nmcli connection add type ethernet ifname "$lan" con-name lab-lan ipv4.method manual \
  ipv4.addresses "10.77.0.$((10 + i))/24" ipv6.method link-local connection.autoconnect yes >/dev/null
nmcli connection up lab-lan >/dev/null
EOF
  date -Is > "$lab/machines/$name/identity"
  lab_ssh "$name" sudo systemctl reboot || true
  sleep 5
  wait_ssh "$name"
}

wait_ssh() {
  local name="$1" t=0
  until lab_ssh "$name" true 2>/dev/null; do
    t=$((t + 2)); [ "$t" -lt 300 ] || die "$name did not answer SSH within 5 minutes (screenshot: scripts/linux-lab.sh shot $name f.png)"
    sleep 2
  done
}

# --- The network ---------------------------------------------------------------

gateway() { ip -4 route show default | awk '{print $3; exit}'; }

net_up() {
  if ! pid_alive "$lab/run/hub.pid"; then
    local ports=()
    for m in "$lab"/machines/*/index; do [ -f "$m" ] && ports+=($((48430 + $(cat "$m")))); done
    setsid python3 -I "$root/scripts/lab/hub.py" 48410 "${ports[@]}" >> "$lab/logs/hub.log" 2>&1 < /dev/null &
    echo $! > "$lab/run/hub.pid"
  fi
  [ -x "$lab/headscale/bin/headscale" ] || fetch headscale
  [ -n "$(gateway)" ] || die "this computer has no default route, which the machines use to reach the control server"
  sed -e "s|@LAB@|$lab/headscale|g" "$root/scripts/lab/headscale.yaml" > "$lab/headscale/config.yaml"
  if ! pid_alive "$lab/run/headscale.pid"; then
    setsid "$lab/headscale/bin/headscale" -c "$lab/headscale/config.yaml" serve >> "$lab/logs/headscale.log" 2>&1 < /dev/null &
    echo $! > "$lab/run/headscale.pid"
    for _ in $(seq 30); do curl -sf http://127.0.0.1:48400/health >/dev/null && break; sleep 0.5; done
  fi
  hs users list -o json 2>/dev/null | grep -q "\"name\": *\"$user\"" || hs users create "$user" >/dev/null
  if [ ! -s "$lab/secrets/preauth-key" ]; then
    local id; id="$(hs users list -o json | python3 -c "import json,sys; print(next(u['id'] for u in json.load(sys.stdin) if u['name']=='$user'))")"
    (umask 077; hs preauthkeys create --user "$id" --reusable --expiration 8760h -o json \
      | python3 -c "import json,sys; print(json.load(sys.stdin)['key'])" > "$lab/secrets/preauth-key")
  fi
}

hs() { "$lab/headscale/bin/headscale" -c "$lab/headscale/config.yaml" "$@"; }

net_down() {
  for p in headscale hub; do
    if pid_alive "$lab/run/$p.pid"; then kill "$(cat "$lab/run/$p.pid")"; fi
    rm -f "$lab/run/$p.pid"
  done
}

# Tailscale from Tailscale's own repository, joined to the lab's control
# server with the lab's pre-auth key (which never leaves secrets/ but for the
# one command that reads it).
tailnet() {
  local name="$1"
  net_up
  lab_ssh "$name" 'bash -s' <<'EOF'
set -e
command -v tailscale >/dev/null && exit 0
. /etc/os-release
if command -v dnf >/dev/null; then
  sudo dnf config-manager addrepo --overwrite --from-repofile="https://pkgs.tailscale.com/stable/fedora/tailscale.repo" >/dev/null
  sudo dnf install -y -q tailscale
else
  # Ubuntu's desktop has wget and no curl.
  wget -qO- "https://pkgs.tailscale.com/stable/ubuntu/$VERSION_CODENAME.noarmor.gpg" | sudo tee /usr/share/keyrings/tailscale-archive-keyring.gpg >/dev/null
  wget -qO- "https://pkgs.tailscale.com/stable/ubuntu/$VERSION_CODENAME.tailscale-keyring.list" | sudo tee /etc/apt/sources.list.d/tailscale.list >/dev/null
  sudo apt-get update -qq && sudo apt-get install -y -qq tailscale
fi
sudo systemctl enable --now tailscaled
EOF
  # The machine's default gateway is this computer's loopback (passt).
  lab_ssh "$name" 'gw="$(ip -4 route show default | awk "{print \$3; exit}")"
    sudo sed -i "/ control.example\$/d" /etc/hosts
    echo "$gw control.example" | sudo tee -a /etc/hosts >/dev/null'
  lab_ssh "$name" "sudo tailscale up --reset --login-server http://control.example:48400 --auth-key \"\$(cat)\" --hostname $name" \
    < "$lab/secrets/preauth-key"
  lab_ssh "$name" tailscale status
}

up() {
  net_up
  local names=("$@")
  [ ${#names[@]} -gt 0 ] || mapfile -t names < <(ls "$lab/machines")
  for n in "${names[@]}"; do
    index_of "$n" >/dev/null
    running "$n" || virsh start "$(dom "$n")" >/dev/null
  done
  for n in "${names[@]}"; do
    wait_ssh "$n"
    first_boot "$n"
    echo "$n: up (ssh: scripts/linux-lab.sh ssh $n; screen: virsh domdisplay $(dom "$n"))"
  done
}

down() {
  for d in "$lab"/machines/*/; do
    [ -d "$d" ] || continue
    local n; n="$(basename "$d")"
    if running "$n"; then virsh shutdown "$(dom "$n")" >/dev/null; fi
  done
  for d in "$lab"/machines/*/; do
    [ -d "$d" ] || continue
    local n t=0; n="$(basename "$d")"
    while running "$n" && [ "$t" -lt 120 ]; do sleep 2; t=$((t + 2)); done
    if running "$n"; then virsh destroy "$(dom "$n")" >/dev/null; fi
  done
  net_down
  echo "Every lab machine is off, and the network is stopped."
}

status() {
  for d in "$lab"/machines/*/; do
    [ -d "$d" ] || continue
    local n; n="$(basename "$d")"
    printf '%-14s %-8s from %-11s ssh 127.0.0.1:%s  LAN 10.77.0.%s  disk %s\n' "$n" \
      "$(virsh domstate "$(dom "$n")" 2>/dev/null | head -1)" "$(cat "$d/base")" "$(ssh_port "$n")" \
      $((10 + $(index_of "$n"))) "$(du -h "$lab/images/$n.qcow2" | cut -f1)"
  done
  pid_alive "$lab/run/hub.pid" && echo "hub: running" || echo "hub: stopped"
  pid_alive "$lab/run/headscale.pid" && echo "headscale: running" || echo "headscale: stopped"
  du -sh "$lab/images" "$lab/iso" 2>/dev/null
}

forget() {
  local name="$1"
  index_of "$name" >/dev/null
  if running "$name"; then virsh destroy "$(dom "$name")" >/dev/null; fi
  virsh snapshot-list --name "$(dom "$name")" 2>/dev/null | while read -r s; do
    if [ -n "$s" ]; then virsh snapshot-delete "$(dom "$name")" "$s" --metadata >/dev/null; fi
  done
  virsh undefine "$(dom "$name")" >/dev/null 2>&1 || true
  rm -rf "${lab:?}/machines/$name" "$lab/images/$name.qcow2"
  if pid_alive "$lab/run/headscale.pid"; then
    local id; id="$(hs nodes list -o json | python3 -c "import json,sys; print(next((str(n['id']) for n in (json.load(sys.stdin) or []) if n.get('given_name')=='$name' or n.get('name')=='$name'), ''))")"
    if [ -n "$id" ]; then hs nodes delete --identifier "$id" --force >/dev/null; fi
  fi
  echo "Forgot $name"
}

[ $# -gt 0 ] || { usage >&2; exit 2; }
cmd="$1"; shift
case "$cmd" in
  fetch) fetch "${1:?}" ;;
  base) base "${1:?}" ;;
  create) create "${1:?}" "${2:-fedora45}" ;;
  up) up "$@" ;;
  down) down ;;
  tailnet) tailnet "${1:?}" ;;
  ssh) n="${1:?}"; shift; lab_ssh "$n" "$@" ;;
  copy) n="${1:?}"; shift; scp "${ssh_opts[@]}" -i "$lab/secrets/id_ed25519" -P "$(ssh_port "$n")" "$@" "$user@127.0.0.1:" ;;
  shot|click|move|drag|scroll|type|key) n="${1:?}"; shift; python3 -I "$root/scripts/lab/input.py" "$(dom "$n")" "$cmd" "$@" ;;
  login)
    n="${1:?}"
    # Wake a blank screen, then Enter: the login screen picks the user, a
    # lock screen shows its password field.
    python3 -I "$root/scripts/lab/input.py" "$(dom "$n")" key shift
    sleep 1
    python3 -I "$root/scripts/lab/input.py" "$(dom "$n")" key ret
    sleep 1.5
    python3 -I "$root/scripts/lab/input.py" "$(dom "$n")" type - < "$lab/secrets/user-password"
    python3 -I "$root/scripts/lab/input.py" "$(dom "$n")" key ret ;;
  snap) virsh snapshot-create-as "$(dom "${1:?}")" "${2:?}" >/dev/null && echo "Kept $1 as $2" ;;
  revert) virsh snapshot-revert "$(dom "${1:?}")" "${2:?}" && echo "$1 is back at $2" ;;
  forget) forget "${1:?}" ;;
  status) status ;;
  -h|--help) usage ;;
  *) usage >&2; exit 2 ;;
esac
