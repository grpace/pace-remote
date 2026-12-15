#!/usr/bin/env bash
# Compiles the viewer's shaders (crates/pace-viewer/shaders/*.wgsl) to the
# SPIR-V headers its C shims include. Run it after changing a shader, and
# commit both. The viewer's build never runs it, so building needs no
# shader compiler.
#
#   scripts/shaders.sh
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"
cd "$root"
export PATH="$HOME/.cargo/bin:$PATH"
shaders=crates/pace-viewer/shaders
cargo build --quiet --release --manifest-path "$shaders/compile/Cargo.toml" \
  --target-dir target/shaders
tool=target/shaders/release/pace-shaders
for shader in yuv444 scale; do
  "$tool" "$shaders/$shader.wgsl" "pace_${shader}_spv" >"crates/pace-viewer/shim/${shader}_spv.h"
  echo "wrote crates/pace-viewer/shim/${shader}_spv.h"
done
