#!/usr/bin/env bash
# Sign the Mac programs built from source with one local identity, so the
# permissions macOS has been given (Screen Recording, Accessibility) carry
# over to the next build.
#
# Why: a build from source is signed ad hoc, and macOS stores a grant
# against an ad-hoc program's exact code hash. Every rebuild is then a
# different program: System Settings shows the switch on, macOS refuses
# the new build and asks again. Signed with a certificate, the stored
# requirement names the certificate instead, which the next build signed
# the same way also meets. See docs/macos.md, "A New Build Loses the
# Permissions".
#
# What it does: the first run makes a self-signed code-signing certificate
# ("Pace Remote Development") in a keychain of its own, with a random
# password kept beside it in a file only you can read. Every run signs
# the programs in target/release with it. It never touches the login
# keychain, needs no password and no Apple account.
#
# What it is not: a release signature. Gatekeeper does not trust it and
# nobody else's Mac will. It is also a key any program running as you can
# sign with, so a program that already runs as you could take on these
# grants without a prompt. That is the usual trade on a development
# machine; releases are signed with a Developer ID.
#
#   scripts/mac-dev-sign.sh            sign the programs in target/release
#   scripts/mac-dev-sign.sh --remove   delete the identity and its keychain
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "mac-dev-sign: this signs Mac programs; run it on the Mac" >&2
    exit 1
fi

NAME="Pace Remote Development"
HOME_DIR="$HOME/Library/Application Support/pace-remote-dev"
KEYCHAIN="$HOME_DIR/signing.keychain-db"
SECRET="$HOME_DIR/keychain-password"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# One trap for the whole run (a second `trap ... EXIT` would replace the
# first): the work folder, which holds the unencrypted key while the
# identity is made, is deleted if a step fails before it is deleted
# below, and the keychain is locked again once it was unlocked.
work=""
unlocked=0
cleanup() {
    if [[ -n "$work" ]]; then rm -rf "$work"; fi
    if [[ "$unlocked" -eq 1 ]]; then
        security lock-keychain "$KEYCHAIN" 2>/dev/null || true
    fi
}
trap cleanup EXIT

# The user's keychain search list, one path per line, without ours.
others() {
    security list-keychains -d user | sed -e 's/^ *"//' -e 's/"$//' | grep -vxF "$KEYCHAIN" || true
}

set_search_list() {
    local list=()
    while IFS= read -r line; do
        [[ -n "$line" ]] && list+=("$line")
    done
    security list-keychains -d user -s "${list[@]}"
}

if [[ "${1:-}" == "--remove" ]]; then
    others | set_search_list
    security delete-keychain "$KEYCHAIN" 2>/dev/null || true
    rm -rf "$HOME_DIR"
    cat <<'TEXT'
Removed the development signing identity. Programs already signed with it
keep running; their next build is signed ad hoc again.

macOS still holds the permission entries it gave these programs. To remove
them: System Settings, Privacy & Security, select each program under Screen
& System Audio Recording and under Accessibility and press the - button. Or,
in a terminal, for each of pace-host, pace-viewer, fleet and pace-remote:
  tccutil reset ScreenCapture com.paceremote.host
  tccutil reset Accessibility com.paceremote.host
TEXT
    exit 0
fi

if [[ ! -f "$KEYCHAIN" ]]; then
    mkdir -p "$HOME_DIR"
    chmod 700 "$HOME_DIR"
    work="$(mktemp -d)"
    (umask 077; openssl rand -hex 24 > "$SECRET")

    cat > "$work/cert.conf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
        -config "$work/cert.conf" \
        -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
    # The archive's password only protects it for the moment it exists.
    openssl pkcs12 -export -name "$NAME" \
        -inkey "$work/key.pem" -in "$work/cert.pem" \
        -out "$work/identity.p12" -passout "file:$SECRET"

    security create-keychain -p "$(cat "$SECRET")" "$KEYCHAIN"
    security set-keychain-settings "$KEYCHAIN"
    security unlock-keychain -p "$(cat "$SECRET")" "$KEYCHAIN"
    security import "$work/identity.p12" -k "$KEYCHAIN" \
        -P "$(cat "$SECRET")" -T /usr/bin/codesign >/dev/null
    # The key is in the keychain now: its unencrypted copy goes at once.
    rm -rf "$work"
    work=""
    # Lets codesign use the key without a dialog.
    security set-key-partition-list -S apple-tool:,apple: -s \
        -k "$(cat "$SECRET")" "$KEYCHAIN" >/dev/null
    { others; echo "$KEYCHAIN"; } | set_search_list
    echo "Made the signing identity \"$NAME\" in $KEYCHAIN"
fi

security unlock-keychain -p "$(cat "$SECRET")" "$KEYCHAIN"
unlocked=1

signed=0
for program in pace-host pace-viewer pace pace-remote; do
    path="$ROOT/target/release/$program"
    [[ -x "$path" ]] || continue
    codesign --force --sign "$NAME" --keychain "$KEYCHAIN" \
        --identifier "com.paceremote.$program" "$path"
    echo "Signed $program: $(codesign -d -r- "$path" 2>&1 | sed -n 's/^designated => //p')"
    signed=$((signed + 1))
done

if [[ "$signed" -eq 0 ]]; then
    echo "mac-dev-sign: nothing to sign in $ROOT/target/release; run cargo build --release first" >&2
    exit 1
fi

cat <<'EOF'

If macOS still holds a grant for an earlier build, remove it once: in
System Settings, Privacy & Security, select the program under Screen &
System Audio Recording and under Accessibility, press the - button, then
start the host and switch the new entries on. Builds signed by this script
after that keep the grants.
EOF
