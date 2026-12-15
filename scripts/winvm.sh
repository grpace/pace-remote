#!/usr/bin/env bash
# Runs a PowerShell command inside a libvirt Windows guest through the QEMU
# guest agent, as SYSTEM, and prints its output. For building and testing
# the Windows binaries from Linux without any network path into the guest.
#
#   scripts/winvm.sh 'Get-ComputerInfo | Select OsName'
#   WINVM=tiny11 WINVM_TIMEOUT=600 scripts/winvm.sh 'cargo test'
#
# The guest reaches this machine's loopback at 10.0.2.2 (QEMU user
# networking), which is how files get in: serve a folder on 127.0.0.1 and
# download from 10.0.2.2 inside the guest.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

vm="${WINVM:-tiny11}"
timeout="${WINVM_TIMEOUT:-120}"
uri="${WINVM_URI:-qemu:///session}"
[ $# -ge 1 ] || { usage >&2; exit 2; }

agent() { virsh -c "$uri" qemu-agent-command "$vm" "$1" --timeout 30; }

# The command travels base64-encoded (UTF-16LE), so quoting inside it is
# never reinterpreted on the way.
encoded="$(printf '%s' "\$ProgressPreference='SilentlyContinue'; $1" | iconv -t UTF-16LE | base64 -w0)"
pid="$(agent "{\"execute\":\"guest-exec\",\"arguments\":{\"path\":\"powershell.exe\",\"arg\":[\"-NoProfile\",\"-NonInteractive\",\"-ExecutionPolicy\",\"Bypass\",\"-EncodedCommand\",\"$encoded\"],\"capture-output\":true}}" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["return"]["pid"])')"

deadline=$((SECONDS + timeout))
while :; do
  status="$(agent "{\"execute\":\"guest-exec-status\",\"arguments\":{\"pid\":$pid}}")"
  if python3 -c 'import json,sys; sys.exit(0 if json.loads(sys.argv[1])["return"]["exited"] else 1)' "$status"; then
    break
  fi
  if [ "$SECONDS" -ge "$deadline" ]; then
    echo "timed out after ${timeout}s (guest process $pid still running)" >&2
    exit 124
  fi
  sleep 1
done

python3 - "$status" <<'PY'
import base64, json, sys
r = json.loads(sys.argv[1])["return"]
for key, stream in (("out-data", sys.stdout), ("err-data", sys.stderr)):
    if key in r:
        stream.write(base64.b64decode(r[key]).decode("utf-8", "replace"))
sys.exit(r.get("exitcode", 1))
PY
