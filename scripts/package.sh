#!/usr/bin/env sh
# Package a built binary: scripts/package.sh <target> <tar.gz|zip> <out-dir>
# Produces <out-dir>/seogo-<target>.<archive> (version-less names so that
# releases/latest/download/<name> always works).
set -eu
target="$1"; kind="$2"; out="$3"
# Windows also gets seogow.exe, which runs seogo without a console window
# (for the autostart and daily commit tasks).
bins=seogo
case "$target" in *windows*) bins="seogo.exe seogow.exe" ;; esac
# where cargo puts it: a program that an earlier build left in ./target is not the one to package
built="${CARGO_TARGET_DIR:-target}"
dir="$built/$target/release"
[ -f "$dir/${bins%% *}" ] || dir="$built/release"
stage="$(mktemp -d)/seogo-$target"
mkdir -p "$stage" "$out"
for b in $bins; do cp "$dir/$b" "$stage/"; done
cp README.md LICENSE-MIT LICENSE-APACHE THIRD-PARTY-LICENSES.txt "$stage/"
out_abs="$(cd "$out" && pwd)"
( cd "$(dirname "$stage")"
  if [ "$kind" = zip ]; then
    if command -v 7z >/dev/null 2>&1; then 7z a -bd "$out_abs/seogo-$target.zip" "seogo-$target" >/dev/null
    else
      # Windows PowerShell needs a Windows path (Git Bash gives /c/...)
      zip_out="$out_abs/seogo-$target.zip"
      if command -v cygpath >/dev/null 2>&1; then zip_out="$(cygpath -w "$zip_out")"; fi
      powershell -NoProfile -Command "Compress-Archive -Path 'seogo-$target' -DestinationPath '$zip_out' -Force"
    fi
  else
    tar czf "$out_abs/seogo-$target.tar.gz" "seogo-$target"
  fi )
# a packer that failed without an error exit must not pass as success
[ -f "$out_abs/seogo-$target.$kind" ] || { echo "package.sh: $out_abs/seogo-$target.$kind was not made" >&2; exit 1; }
echo "$out_abs/seogo-$target.$kind"
