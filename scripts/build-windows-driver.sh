#!/usr/bin/env bash
# Builds Pace Remote's Windows display driver (packaging/windows/driver/)
# on this Linux machine, into target/windows-driver/: pace-display.dll and
# pace-display.inf. The catalog is made and signed later, on the computer
# that installs the driver (docs/windows.md, "Add Screens on This Computer").
#
# It needs clang-cl and lld-link, the Windows SDK and C runtime that
# cargo-xwin downloads the first time it runs (cargo xwin build --target
# x86_64-pc-windows-msvc -p pace-viewer), msitools (msiextract), and
# Microsoft's Windows Driver Kit: the headers and libraries of the released
# WDK installer, under Microsoft's released license terms
# (packaging/windows/driver/README.md quotes them). This script downloads
# those parts of the installer from Microsoft, checks each file against a
# fixed hash and unpacks them into your cache folder: none of the kit is in
# this repository. (The kit's NuGet packages are not used: every version of
# them carries Microsoft's pre-release terms, which forbid distributing.)
set -euo pipefail
# shellcheck source=scripts/common.sh
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
help_asked "$@"

src="$root/packaging/windows/driver"
out="$root/target/windows-driver"

# The WDK for Windows 11, version 25H2 (10.0.26100.6584): the
# installer Microsoft links as "WDK" for that version, wdksetup.exe, fetches
# these files from the folder beside it. Its manifest names the three
# packages below, and gives each file's SHA-1; the SHA-256 here were taken
# from those same files.
wdk_version=10.0.26100.6584
wdk_base=https://download.microsoft.com/download/41fb59c2-1723-45f9-a270-96b73ad58233/KIT_BUNDLE_WDK_MEDIACREATION/Installers
wdk_files=(
  "d84c14d173d8307c35d2a63cd956cc672d4fcfef5239c3bf78de63170814bc69 Windows Driver Kit Headers and Libs-x86_en-us.msi"
  "79d3c657a80e1772555fdc4f6edd289da2f4d573c8305ac901ed36f3c9a93289 5dff49697d4c9df7484701ba16efae5b.cab"
  "78b2805cc2cd651e95bb29fd752fde26a8faf5e3358bcad609468e32efc1375d 7dac4cb93ef55ec6e619a7c09c170dca.cab"
  "341c5b0d21b7a1ab35e59ee99ec26909b42339560a245d6088b5d83e8f4f2793 71462b3b74a2af35eaa5998e47f2b93e.cab"
  "0e054d4359d55658dbdeb8a08fba2fd4ed7520d6e000b7287799caf4bb1cc321 Windows Driver Framework Headers and Libs OnecoreUAP-x86_en-us.msi"
  "2e6d118de76833a75f5deb5767abfc9da97d61b2e6a360f810df44400b182079 8d274541b04c7127be5ba5bfff171ccd.cab"
  "66d8f601c49c368d1aac092ea90a84b1d4aef9160b27069c55d30b141bad2406 ea20cdbae1705e7cba3c1275e6ae3a18.cab"
  "6d4e6fa74bc3d34d2546df6431fe7b715874a53e94a4fd43240189a65221c2e0 ac904d4aeb62e78c6eabe2778248f82c.cab"
  "103d3c6de7f74b2dde6638883fad52a8559e39d4ef3b4bd8436ac83888f0c499 Windows Driver Kit Headers and Libs OnecoreUAP-x86_en-us.msi"
  "0e7cd9305ab202c534715c7278ba2f0797b0dd8248a959f90eef68940b436558 89765bf9e0a2940d377524ab7a3265ee.cab"
  "34d5690f522f90de6b952ac72aef01aa3a0f7475d361f18b9398d8d49839ac30 ce5e81dd918db3e2635e1c3254981573.cab"
  "5daa84cb4fbfe45f5fdc2cef4ff12410238b5f49392f6eca28afc1e1c9a8b5be 496a5fdf75b1f394bd025bdd8c26aae5.cab"
  "d1c46ae687d7482fb832e251f3dd60f482ce76c14f5d1a1f6e118657c57384fe 3c5dda834554dec4f36c325010743ed5.cab"
  "249d9407cd3a416e2daeb8971fb30c0a189ce79ec862feb4a11b9416d7e946c9 92343df6753e5804c5ebafe65c52b5d1.cab"
  "e78ee80973c5f7dd54e5757ae8f8db934282ec569e8e7c0a06c33934b7e1c314 511da5e1c0cf6c493440f99ccc4fe998.cab"
  "8f9ac10de119acbe0779ef067fe694373b12b3b5e473a178233dc23d7be53a0d 4c94d2308878ff7087001dbfc2ec1082.cab"
)
umdf=2.25
iddcx=1.4
sdk=10.0.26100.0

for tool in clang-cl lld-link curl sha256sum python3; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool is not installed"
done
xwin="${XWIN_CACHE_DIR:-$HOME/.cache/cargo-xwin}/xwin"
[ -d "$xwin/sdk/include/um" ] || die "no Windows SDK in $xwin: run cargo xwin build --target x86_64-pc-windows-msvc -p pace-viewer once"

cache="${XDG_CACHE_HOME:-$HOME/.cache}/pace-remote/wdk/installer-$wdk_version"
kit="$cache/kit/Program Files/Windows Kits/10"
if [ ! -f "$kit/Lib/wdf/umdf/x64/$umdf/WdfDriverStubUm.lib" ]; then
  command -v msiextract >/dev/null 2>&1 \
    || die "msiextract is not installed (Fedora: dnf install msitools; Debian and Ubuntu: apt install msitools)"
  echo "Downloading the Windows Driver Kit $wdk_version's headers and libraries from Microsoft..."
  mkdir -p "$cache/files"
  for entry in "${wdk_files[@]}"; do
    sum="${entry%% *}"
    name="${entry#* }"
    file="$cache/files/$name"
    if [ ! -f "$file" ]; then
      url="$wdk_base/$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$name")"
      curl -fsSL -o "$file.part" "$url" || die "could not download $url"
      mv "$file.part" "$file"
    fi
    echo "$sum  $file" | sha256sum -c --quiet - || die "the hash of $name is wrong: delete $file"
  done
  rm -rf "$cache/kit"
  mkdir -p "$cache/kit"
  for entry in "${wdk_files[@]}"; do
    name="${entry#* }"
    case "$name" in
      *.msi) (cd "$cache/files" && msiextract -C "$cache/kit" "$name" >/dev/null) \
        || die "could not unpack $name" ;;
    esac
  done
  [ -f "$kit/Lib/wdf/umdf/x64/$umdf/WdfDriverStubUm.lib" ] || die "the kit unpacked without its UMDF $umdf library"
fi

mkdir -p "$out"
# The kit's headers name each other in whatever case they like, which works
# on Windows' file system only. Links in the case they ask for, made once.
shim="$out/include"
rm -rf "$shim"
mkdir -p "$shim"
python3 -I - "$shim" "$kit/Include/$sdk/um" "$kit/Include/$sdk/shared" \
  "$kit/Include/wdf/umdf/$umdf" "$kit/Include/$sdk/um/iddcx/$iddcx" \
  "$xwin/sdk/include/um" "$xwin/sdk/include/shared" "$xwin/sdk/include/ucrt" <<'PY_SHIM'
import os, re, sys
shim, dirs = sys.argv[1], sys.argv[2:]
have, lower = set(), {}
for d in dirs:
    for f in os.listdir(d):
        if os.path.isfile(os.path.join(d, f)):
            have.add(f)
            lower.setdefault(f.lower(), os.path.join(d, f))
wanted = set()
for d in dirs[:4]:
    for f in os.listdir(d):
        path = os.path.join(d, f)
        if os.path.isfile(path):
            text = open(path, encoding="latin-1").read()
            wanted.update(re.findall(r'^\s*#\s*include\s*[<"]([^">/\\]+)[">]', text, re.M))
for name in wanted - have:
    if name.lower() in lower:
        os.symlink(lower[name.lower()], os.path.join(shim, name))
PY_SHIM
inc=(
  -imsvc "$xwin/crt/include"
  -imsvc "$xwin/sdk/include/ucrt"
  -imsvc "$xwin/sdk/include/um"
  -imsvc "$xwin/sdk/include/shared"
  -imsvc "$kit/Include/$sdk/um"
  -imsvc "$kit/Include/$sdk/shared"
  -imsvc "$kit/Include/wdf/umdf/$umdf"
  -imsvc "$kit/Include/$sdk/um/iddcx/$iddcx"
  -imsvc "$shim"
)
clang-cl --target=x86_64-pc-windows-msvc /nologo /c /std:c++17 /O2 /MT /GR- /EHs-c- /GS /guard:cf /W3 \
  /Brepro -Wno-unknown-pragmas -Wno-ignored-attributes -Wno-nonportable-include-path -Wno-microsoft-anon-tag \
  /DUNICODE /D_UNICODE /DUMDF_DRIVER /D_WIN64 /D_AMD64_ /DAMD64 \
  /DWINVER=0x0A00 /D_WIN32_WINNT=0x0A00 /DNTDDI_VERSION=0x0A000008 \
  /DUMDF_VERSION_MAJOR=2 /DUMDF_VERSION_MINOR=25 \
  /DIDDCX_VERSION_MAJOR=1 /DIDDCX_VERSION_MINOR=4 /DIDDCX_MINIMUM_VERSION_REQUIRED=4 \
  "${inc[@]}" "/Fo$out/pace-display.obj" "$src/pace-display.cpp"

# Control Flow Guard, with the C runtime Windows carries (ucrt.lib). The static
# libucrt.lib cannot be used: its objects list their call targets in the older
# .gfids$x section, which lld-link does not read, so its own start-up functions
# are missing from the guard table and the driver's host process stops with a
# guard failure as the DLL loads.
lld-link /nologo /dll /brepro /guard:cf /subsystem:windows,10.0 /machine:x64 \
  /entry:_DllMainCRTStartup /export:FxDriverEntryUm \
  "/out:$out/pace-display.dll" "$out/pace-display.obj" \
  "/libpath:$xwin/crt/lib/x86_64" \
  "/libpath:$xwin/sdk/lib/um/x86_64" \
  "/libpath:$xwin/sdk/lib/ucrt/x86_64" \
  "$kit/Lib/wdf/umdf/x64/$umdf/WdfDriverStubUm.lib" \
  "$kit/Lib/$sdk/um/x64/iddcx/$iddcx/iddcxstub.lib" \
  d3d11.lib dxgi.lib avrt.lib kernel32.lib ntdll.lib libcmt.lib libvcruntime.lib ucrt.lib /nodefaultlib:libucrt.lib
rm -f "$out/pace-display.obj" "$out/pace-display.lib"
python3 -I - "$out/pace-display.dll" <<'PY_GUARD' || die "the driver was built without Control Flow Guard"
import struct, sys
image = open(sys.argv[1], "rb").read()
header = struct.unpack_from("<I", image, 0x3C)[0]
characteristics = struct.unpack_from("<H", image, header + 24 + 70)[0]
sys.exit(0 if characteristics & 0x4000 else 1)
PY_GUARD
cp "$src/pace-display.inf" "$out/pace-display.inf"
echo "Built $out/pace-display.dll"
