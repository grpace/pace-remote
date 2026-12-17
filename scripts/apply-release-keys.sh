#!/usr/bin/env bash
# Puts the public halves of new release keys into the repository, after the
# maintainer has made the keys and kept their secret halves offline:
#
#   - the stable and nightly keys the programs trust
#     (crates/pace-update/src/lib.rs, pace_update::TRUSTED_KEYS)
#   - the Android app's signing certificate, which docs/android.md gives so
#     a person can check an APK
#   - the apt and dnf repository key's fingerprint, which docs/linux.md
#     gives so a person can check pace-remote.asc
#
# then runs scripts/ci.sh --quick and commits those files alone.
#
#   scripts/apply-release-keys.sh FILE [--no-commit] [--test]
#
# FILE holds public halves only, as key=value lines: stable_release_key and
# nightly_release_key (64 hex digits each), android_cert_sha256 (64 hex
# digits) and repo_gpg_fingerprint (40 hex digits). A file marked test=1
# holds throwaway keys: it is refused unless --test is given, and --test
# never commits.
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

file="" commit=1 test=0
for arg in "$@"; do
  case "$arg" in
    --no-commit) commit=0 ;;
    --test) test=1 commit=0 ;;
    -*) usage >&2; exit 2 ;;
    *) [ -z "$file" ] || die "one FILE only"; file="$arg" ;;
  esac
done
[ -n "$file" ] || { usage >&2; exit 2; }
[ -r "$file" ] || die "cannot read $file"

value() { sed -n "s/^$1=//p" "$file" | head -1; }
stable="$(value stable_release_key)"
nightly="$(value nightly_release_key)"
android="$(value android_cert_sha256 | tr A-F a-f | tr -d ':')"
repo_fpr="$(value repo_gpg_fingerprint | tr a-f A-F | tr -d ' ')"
[[ "$stable" =~ ^[0-9a-f]{64}$ ]] || die "$file has no stable_release_key of 64 hex digits"
[[ "$nightly" =~ ^[0-9a-f]{64}$ ]] || die "$file has no nightly_release_key of 64 hex digits"
[ "$stable" != "$nightly" ] || die "the stable and nightly keys are the same key"
[[ "$android" =~ ^[0-9a-f]{64}$ ]] || die "$file has no android_cert_sha256 of 64 hex digits"
[[ "$repo_fpr" =~ ^[0-9A-F]{40}$ ]] || die "$file has no repo_gpg_fingerprint of 40 hex digits"
if [ "$(value test)" = 1 ] && [ "$test" = 0 ]; then
  die "$file holds throwaway test keys (test=1): refused. --test applies them without committing, for a scratch checkout only"
fi

cd "$root"
files=(crates/pace-update/src/lib.rs docs/android.md docs/linux.md docs/security.md)
git diff --quiet -- "${files[@]}" && git diff --cached --quiet -- "${files[@]}" ||
  die "these have uncommitted changes; commit or set them aside first: ${files[*]}"

python3 -I - "$stable" "$nightly" "$android" "$repo_fpr" <<'PY'
import re, sys
stable, nightly, android, fpr = sys.argv[1:]

def edit(path, change):
    text = open(path, encoding="utf-8").read()
    new = change(text)
    if new != text:
        open(path, "w", encoding="utf-8").write(new)
        print(f"  changed {path}")
    else:
        print(f"  already current: {path}")

def sub_once(pattern, repl, text, what, flags=0):
    new, n = re.subn(pattern, lambda _m: repl, text, count=1, flags=flags)
    if n != 1:
        sys.exit(f"apply-release-keys: cannot find {what}")
    return new

def key_block(name, hexkey, stable_flag, comments):
    b = bytes.fromhex(hexkey)
    rows = [", ".join(f"0x{x:02x}" for x in b[i:i + 15]) + "," for i in range(0, 32, 15)]
    body = "".join(f"        {r}\n" for r in rows)
    return (f"// {'stable' if stable_flag else 'nightly'}: {hexkey}\n" + comments
            + f"const {name}: TrustedKey = TrustedKey {{\n    key: [\n{body}    ],\n"
            + f"    stable: {'true' if stable_flag else 'false'},\n}};\n")

def block_pattern(tag, name):
    return (rf"// {tag}: [0-9a-f]{{64}}\n(?:// .*\n)*const {name}: TrustedKey = TrustedKey \{{\n"
            r"    key: \[\n(?:        .*\n)+    \],\n    stable: (?:true|false),\n\};\n")

def flexible(words, prefix=""):
    # The old wording, matched across any line breaks, indentation and
    # comment markers (prefix: "///" in Rust).
    gap = r"\s+" + (rf"(?:{re.escape(prefix)}\s+)?" if prefix else "")
    return gap.join(re.escape(w) for w in words.split())

def rust(text):
    text = sub_once(block_pattern("nightly", "NIGHTLY_KEY"),
                    key_block("NIGHTLY_KEY", nightly, False, ""), text, "NIGHTLY_KEY")
    text = sub_once(block_pattern("stable", "STABLE_KEY"),
                    key_block("STABLE_KEY", stable, True,
                              "// Its secret half is kept offline, in the maintainer's password manager.\n"),
                    text, "STABLE_KEY")
    old = flexible("The nightly key's secret half exists only as a secret of the release workflow. "
                   "The stable key's secret half is kept offline by the maintainer, so no workflow "
                   "can sign a stable release.", "///")
    return re.sub(old, "The nightly key's secret half is a secret of the release workflow, with a\n"
                       "/// copy the maintainer keeps offline. The stable key's secret half is kept\n"
                       "/// offline by the maintainer only, so no workflow can sign a stable release.",
                  text, count=1)

def android_md(text):
    para = ("To check that the APK is the project's, on a computer with Android's build\n"
            "tools: `apksigner verify --print-certs pace-remote-<version>-android.apk`\n"
            "prints its signing certificate's \"certificate SHA-256 digest\", which must be\n"
            f"`{android}`.\n"
            "Install the update over the current APK to keep your fleet. If Android\n"
            "reports a signature conflict, check where both copies came from before\n"
            "removing either.\n")
    return sub_once(r"^To check that the APK is the project's.*?\n(?=\n)", para, text,
                    "the paragraph on checking an APK in docs/android.md", re.S | re.M)

def linux_md(text):
    para = ("The repository's signing key, `pace-remote.asc`, has the fingerprint\n"
            f"`{fpr}`; `gpg --show-keys pace-remote.asc`\n"
            "prints it, to compare before you trust the key.\n")
    if re.search(r"^The repository's signing key, `pace-remote\.asc`", text, re.M):
        return sub_once(r"^The repository's signing key, `pace-remote\.asc`.*?\n(?=\n)", para, text,
                        "the repository key paragraph", re.S | re.M)
    anchor = "sudo apt update && sudo apt install pace-remote\n```\n"
    if text.count(anchor) != 1:
        sys.exit("apply-release-keys: cannot find the install commands in docs/linux.md")
    return text.replace(anchor, anchor + "\n" + para)

def security_md(text):
    old = flexible("- The **nightly key** exists only as a repository secret and signs nightlies only. "
                   "The **stable key** is kept by the maintainer, signs on the maintainer's machine, "
                   "and never reaches the workflow.")
    return re.sub(old, "- The **nightly key** is a repository secret, with a copy the maintainer keeps offline, and signs\n"
                       "  nightlies only. The **stable key** is kept by the maintainer, signs on the maintainer's machine,\n"
                       "  and never reaches the workflow.",
                  text, count=1)

edit("crates/pace-update/src/lib.rs", rust)
edit("docs/android.md", android_md)
edit("docs/linux.md", linux_md)
edit("docs/security.md", security_md)
PY

if git diff --quiet -- "${files[@]}"; then
  echo "Nothing changed: the repository already holds these public halves."
  exit 0
fi
git diff --stat -- "${files[@]}"

echo
echo "Running scripts/ci.sh --quick..."
scripts/ci.sh --quick || die "scripts/ci.sh --quick failed: the edits are left in place to look at (git diff)"

if [ "$commit" = 0 ]; then
  echo
  echo "Applied, not committed$([ "$test" = 1 ] && echo " (test keys: never commit or push these)")."
  exit 0
fi
git add -- "${files[@]}"
git commit --quiet -m "chore(release): trust the release keys made for the public launch" -m \
"Every release key was made anew before the repository goes public, so
nothing that ever sat in the private repository's secrets or this
machine's build folders can sign for the public one. The programs now
trust only the new stable and nightly keys, and the docs give the new
Android signing certificate and package repository key, for a person to
check what they download.

Stable key ${stable}
Nightly key ${nightly}
Android certificate SHA-256 ${android}
Repository key ${repo_fpr}" -- "${files[@]}"
git log --oneline -1
