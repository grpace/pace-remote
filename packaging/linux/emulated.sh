#!/bin/sh
# Runs a command in a container of another processor's system, on a machine
# whose kernel has no emulator registered for it: scripts/package.sh check
# starts this script under qemu-user (mounted at /qemu), and it registers
# that emulator for every program the command starts, in a binfmt_misc of
# the container's own (a kernel since 6.7 gives each user namespace one),
# so nothing changes outside the container.
#
#   /qemu /bin/sh /emulated.sh ARCH COMMAND...
#
# The mask leaves out bytes 8 to 10, where an AppImage writes "AI" and its
# type: qemu's usual registration matches them and so passes AppImages by.
set -eu
arch="$1"
shift
case "$arch" in
  aarch64)
    magic='\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00'
    mask='\xff\xff\xff\xff\xff\xff\xff\x00\x00\x00\x00\xff\xff\xff\xff\xff\xfe\xff\xff\xff'
    ;;
  x86_64)
    magic='\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00'
    mask='\xff\xff\xff\xff\xff\xfe\xfe\x00\x00\x00\x00\xff\xff\xff\xff\xff\xfe\xff\xff\xff'
    ;;
  *) echo "emulated: no emulator for $arch" >&2; exit 1 ;;
esac
# Until it is registered, every other program is started through the
# emulator by name.
/qemu /bin/mkdir -p /run/binfmt
/qemu /bin/mount -t binfmt_misc binfmt_misc /run/binfmt \
  || { echo "emulated: this kernel gives a container no binfmt_misc of its own (Linux 6.7 or newer does)" >&2; exit 1; }
# F: the emulator is opened now, so it need not be found again inside
# each program's own view of the files.
printf ':pace-%s:M::%s:%s:/qemu:F\n' "$arch" "$magic" "$mask" >/run/binfmt/register
exec "$@"
