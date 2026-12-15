# shellcheck shell=bash
# What the scripts share. Sourced, never run:
#
#   . "$(dirname "${BASH_SOURCE[0]}")/common.sh"
#
# A script's usage is the comment block at its top, under the shebang:
# `usage` prints it, so the words a person reads in the file and after
# --help are the same ones.

# The script's name in its messages, its file name without .sh, and the
# file itself, wherever the script has gone since it started.
prog="$(basename "$0" .sh)"
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"

# root: the repository.
# shellcheck disable=SC2034 # used by the scripts that source this
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# die MESSAGE: says what went wrong, named for the script, and stops.
die() {
  echo "$prog: $*" >&2
  exit 1
}

# need TOOL [HOW]: stops when TOOL is not installed, saying how to get it.
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is not installed${2:+ ($2)}"; }

# usage: the comment block at the top of the script, without its "# ".
usage() { awk 'NR == 1 && /^#!/ { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$self"; }

# help_asked "$@": prints the usage and exits when the first argument is
# -h or --help.
help_asked() {
  case "${1:-}" in
    -h | --help)
      usage
      exit 0
      ;;
  esac
}
