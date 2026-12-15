#!/usr/bin/env bash
# Makes crates/pace-host/shim/scale.ptx from scale.cu: the box filter NVENC
# on Linux scales with (see the top of scale.cu). Needs clang with its
# NVPTX target (Fedora's and Debian's have it); no CUDA toolkit. The PTX is
# checked in, so building the host never needs this.
#
# sm_50 (Maxwell) is the oldest GPU a driver new enough for NVENC's API
# (530 and later) runs; the driver compiles the PTX for whichever GPU it
# finds, newer ones included.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"
cd "$(dirname "$0")/../crates/pace-host/shim"
clang -x cuda --cuda-device-only -nocudainc -nocudalib --cuda-gpu-arch=sm_50 \
  -O3 -S -o scale.ptx scale.cu
echo "wrote $(pwd)/scale.ptx"
