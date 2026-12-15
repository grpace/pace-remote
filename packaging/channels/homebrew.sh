#!/usr/bin/env bash
# The Homebrew cask for a stable release, Casks/pace-remote.rb, written
# into a folder (the tap's git checkout, grpace/homebrew-tap, or any folder
# to look at).
#
#   packaging/channels/homebrew.sh VERSION DMG OUT
#
# VERSION is the release's (0.1.0), DMG the release's
# pace-remote-VERSION-macos-arm64.dmg (only its SHA-256 is read), OUT the
# folder. Then `brew install grpace/tap/pace-remote`. The release workflow
# (.github/workflows/channels.yml) runs it on each stable release and
# pushes the result; packaging/README.md, "Release Channels".
set -euo pipefail

# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/../../scripts/common.sh"
help_asked "$@"
[ $# -eq 3 ] || { usage >&2; exit 2; }
version="$1" dmg="$2" out="$3"
repo="${PACE_REPO:-grpace/pace-remote}"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "$version is not a stable version"
[ -f "$dmg" ] || die "no file at $dmg"
sum="$(shasum -a 256 "$dmg" 2>/dev/null || sha256sum "$dmg")"
sum="${sum%% *}"
mkdir -p "$out/Casks"

cat >"$out/Casks/pace-remote.rb" <<EOF
# Written by packaging/channels/homebrew.sh in Pace Remote's repository, on
# each stable release: change that script, not this file.
cask "pace-remote" do
  version "$version"
  sha256 "$sum"

  url "https://github.com/$repo/releases/download/v#{version}/pace-remote-#{version}-macos-arm64.dmg"
  name "Pace Remote"
  desc "Open your own computers from any of your devices"
  homepage "https://github.com/$repo"

  # The app updates itself (Settings, About), from the same signed releases.
  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Pace Remote.app"
  binary "#{appdir}/Pace Remote.app/Contents/MacOS/pace"

  zap trash: [
    "~/Library/Application Support/pace-remote",
    "~/Library/LaunchAgents/pace-host.plist",
  ]
end
EOF
echo "wrote $out/Casks/pace-remote.rb for $version"
