#!/usr/bin/env bash
# Installs a git pre-push hook that runs `scripts/ci.sh --quick` (test
# keys, format, clippy, tests, test switches in the release programs, and
# the docs) before every push. Opt-in: nothing runs this for you.
#
#   scripts/install-hooks.sh              install the hook
#   scripts/install-hooks.sh --uninstall  remove it
#
# Skip the hook for one push with `git push --no-verify`. Hooks are shared
# by every worktree of a repository; the hook runs the checks of whichever
# worktree is pushing. An existing pre-push hook that this script did not
# write is left alone.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

marker="installed by scripts/install-hooks.sh"
hooks="$(git -C "$root" rev-parse --path-format=absolute --git-path hooks)"
hook="$hooks/pre-push"

ours() { [ -f "$hook" ] && grep -q "$marker" "$hook"; }

case "${1:-}" in
  "")
    if [ -e "$hook" ] && ! ours; then
      echo "$hook already exists and was not written by this script; leaving it alone." >&2
      echo "Add this line to it instead: \"\$(git rev-parse --show-toplevel)/scripts/ci.sh\" --quick" >&2
      exit 1
    fi
    mkdir -p "$hooks"
    cat >"$hook" <<EOF
#!/usr/bin/env bash
# Pre-push hook, $marker.
# Runs the quick checks (scripts/ci.sh --quick). Skip once with
# \`git push --no-verify\`; remove with scripts/install-hooks.sh --uninstall.
exec "\$(git rev-parse --show-toplevel)/scripts/ci.sh" --quick
EOF
    chmod +x "$hook"
    echo "Installed $hook"
    ;;
  --uninstall)
    if ours; then
      rm "$hook"
      echo "Removed $hook"
    else
      echo "No pre-push hook from this script is installed."
    fi
    ;;
  *)
    usage >&2
    exit 2
    ;;
esac
