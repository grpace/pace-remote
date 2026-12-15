#!/bin/sh
# Proves the AppImage the way a person meets it: on a system it was not
# built on, as an ordinary user, with no package manager. It runs each
# program from the file (with FUSE when the container was given it, and
# unpacked for the run without), adds it to the launcher, moves the file,
# points the launcher at where it went, takes it out again, unpacks the
# file into a folder and runs the programs from there, and looks for
# anything left behind.
#
# Run it in a throwaway container, never on a machine you keep:
#
#   scripts/package.sh check target/package/pace-remote-…-linux-x86_64.AppImage --in ubuntu:24.04
#
# The container needs only what any desktop has and a minimal image may
# lack: the C++ runtime's libgcc, and FUSE's fusermount3 for mounting
# without root. This installs those as root first. A container has no
# desktop and no service manager, so a window opening and the service
# starting are not proven here.
set -eu

appimage="$1"
[ "$(id -u)" = 0 ] || { echo "check: run this in a container, as root" >&2; exit 1; }
say() { printf '\n== %s\n' "$*"; }
fail() { echo "check: FAILED: $*" >&2; exit 1; }

if command -v apt-get >/dev/null 2>&1; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq && apt-get install -y -qq libgcc-s1 ca-certificates fuse3 >/dev/null 2>&1
elif command -v dnf >/dev/null 2>&1; then
  dnf install -y util-linux shadow-utils libgcc fuse3 >/dev/null 2>&1
elif command -v pacman >/dev/null 2>&1; then
  pacman -Sy --noconfirm fuse3 >/dev/null 2>&1
elif command -v zypper >/dev/null 2>&1; then
  zypper -n install libgcc_s1 fuse3 shadow util-linux findutils >/dev/null 2>&1
fi
command -v find >/dev/null 2>&1 || fail "this image has no find, so what is left behind cannot be looked for"
( . /etc/os-release && echo "On $PRETTY_NAME, $(ldd --version | head -n1)" )

useradd -m tester 2>/dev/null || true
home=/home/tester
as() { runuser -u tester -- env HOME=$home PATH="$home/.local/bin:$PATH" "$@"; }
before="$(find $home | sort)"
programs="pace-remote pace pace-host pace-viewer"

as mkdir $home/Downloads
file=$home/Downloads/$(basename "$appimage")
as cp "$appimage" "$file"
as chmod +x "$file"

say "Without FUSE: unpacked for the run"
for program in $programs; do
  printf '%s --version: ' "$program"
  as env APPIMAGE_EXTRACT_AND_RUN=1 "$file" "$program" --version || fail "$program --version, unpacked"
done
as "$file" --appimage-extract-and-run pace-host --help >/dev/null || fail "--appimage-extract-and-run"

fuse=0
if [ -c /dev/fuse ] && command -v fusermount3 >/dev/null 2>&1 && as "$file" pace-remote --version >/dev/null 2>&1; then
  say "With FUSE: mounted"
  for program in $programs; do
    printf '%s --version: ' "$program"
    as "$file" "$program" --version || fail "$program --version, mounted (is /dev/fuse usable here?)"
    as "$file" "$program" --help >/dev/null || fail "$program --help"
  done
  fuse=1
  say "By a linked name"
  as ln -s "$file" $home/pace-host
  as $home/pace-host --version || fail "pace-host by a linked name"
  as rm $home/pace-host
else
  say "With FUSE: SKIPPED (no usable /dev/fuse in this container)"
fi
# The rest runs the file the way this system can.
run() { if [ "$fuse" = 1 ]; then as "$file" "$@"; else as env APPIMAGE_EXTRACT_AND_RUN=1 "$file" "$@"; fi; }
as_cmd() { if [ "$fuse" = 1 ]; then as "$@"; else as env APPIMAGE_EXTRACT_AND_RUN=1 "$@"; fi; }

say "pace-host doctor"
run pace-host doctor >/tmp/doctor.log 2>&1 && code=0 || code=$?
grep -E '^\[' /tmp/doctor.log
[ "$code" -le 1 ] || fail "doctor ended with $code"
run pace-host openh264 status | tail -n1

say "This copy updates itself, as one file"
run pace-host update --check 2>&1 | tee /tmp/update.log
grep -q "package manager\|Mac app" /tmp/update.log && fail "an AppImage must not leave updates to a package manager"
grep -q "the AppImage $file" /tmp/update.log || fail "update --check does not name the AppImage file"

say "Add to the launcher"
run pace launcher add || fail "pace launcher add"
entry=$home/.local/share/applications/pace-remote.desktop
for path in "$entry" $home/.local/share/icons/hicolor/256x256/apps/pace-remote.png \
    $home/.local/bin/pace-remote $home/.local/bin/pace $home/.local/bin/pace-host $home/.local/bin/pace-viewer; do
  [ -e "$path" ] || fail "$path is missing"
done
grep -E '^(Exec|TryExec)=' "$entry"
grep -q "^TryExec=$file\$" "$entry" || fail "the launcher entry does not name the AppImage file"
grep -q "^Exec=.*\"$file\" \"pace-remote\" -- %u\$" "$entry" || fail "the launcher entry does not start the app from the AppImage file"
grep -rq '\.mount_\|appimage_extracted' "$entry" $home/.local/bin && fail "something names the mount, which is gone after the run"
printf 'the command pace-host, by name: '; as_cmd pace-host --version || fail "the command in ~/.local/bin"
run pace launcher | tee /tmp/launcher.log
grep -q "it opens this copy" /tmp/launcher.log || fail "the launcher is not said to open this copy"

say "Move the file"
as mkdir $home/Applications
moved=$home/Applications/Pace-Remote.AppImage
as mv "$file" "$moved"
file="$moved"
as_cmd pace-host --version 2>/dev/null && fail "the command still ran after the file moved"
run pace launcher | tee /tmp/launcher.log
grep -q "isn't there anymore" /tmp/launcher.log || fail "the move is not said"
run pace launcher add || fail "pace launcher add, after the move"
grep -q "^TryExec=$file\$" "$entry" || fail "the launcher entry was not pointed at the moved file"
printf 'the command pace-host, after pointing it here: '; as_cmd pace-host --version || fail "the command after the move"

say "Take it out of the launcher"
run pace launcher remove || fail "pace launcher remove"
[ ! -e "$entry" ] || fail "the launcher entry is still there"
[ ! -e $home/.local/bin/pace ] || fail "the commands are still there"

say "Unpacked into a folder: every library is here, and the bundled ones are the ones used"
( cd $home && as "$file" --appimage-extract >/dev/null ) || fail "--appimage-extract"
dest=$home/squashfs-root/usr/bin
[ -f $home/squashfs-root/usr/share/metainfo/com.paceremote.app.metainfo.xml ] || fail "the metainfo is missing"
grep -q '<launchable type="desktop-id">pace-remote.desktop</launchable>' \
  $home/squashfs-root/usr/share/metainfo/com.paceremote.app.metainfo.xml || fail "the metainfo names another desktop entry"
for program in $programs; do
  if ldd "$dest/$program" | grep "not found"; then fail "$program misses a library"; fi
done
ldd "$dest/pace-viewer" | grep -E 'SDL3|avcodec|avutil|swresample' | sed 's/ (0x.*//'
ldd "$dest/pace-viewer" | grep -E 'SDL3|avcodec' | grep -qv "$dest" && fail "the viewer loads a library from outside its folder"
for program in $programs; do
  printf '%s --version, from the folder: ' "$program"
  as "$home/squashfs-root/AppRun" "$program" --version || fail "$program from the unpacked folder"
done
as "$dest/pace-host" update --check 2>&1 | head -n1 | tee /tmp/update.log
grep -q "installed in $dest" /tmp/update.log || fail "an unpacked copy does not update its folder"
as "$dest/pace" launcher add || fail "pace launcher add, from the folder"
grep -q "^TryExec=$dest/pace-remote\$" "$entry" || fail "the launcher entry does not name the folder's program"
printf 'the command pace-host, by name, from the folder: '; as pace-host --version || fail "the folder's command in ~/.local/bin"
as "$dest/pace" launcher remove >/dev/null || fail "pace launcher remove, from the folder"
[ ! -e "$entry" ] || fail "the launcher entry is still there"

say "Remove"
rm -rf $home/squashfs-root "$file" $home/Applications $home/Downloads
after="$(find $home | sort)"
left="$(printf '%s\n' "$after" | grep -vxF "$before" || true)"
# The person's own folder stays on purpose (keys, settings, the OpenH264
# they downloaded), and so do the empty folders that were made.
unexpected="$(printf '%s\n' "$left" | grep -v "^$home/.local/share/pace-remote" \
  | while read -r path; do [ -z "$path" ] || [ -d "$path" ] || echo "$path"; done)"
printf '%s\n' "$left" | grep -c . | sed 's/^/paths left (the data folder and empty folders): /'
[ -z "$unexpected" ] || fail "left behind: $unexpected"
# What the runtime leaves when it unpacks for a run.
find /tmp -maxdepth 1 -name 'appimage_extracted_*' 2>/dev/null | sed 's/^/left in the temporary folder by unpacked runs: /' || true
echo
echo "check: PASSED for $(basename "$appimage")"
