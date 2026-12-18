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
dir="target/$target/release"
[ -f "$dir/${bins%% *}" ] || dir="target/release"
stage="$(mktemp -d)/seogo-$target"
mkdir -p "$stage" "$out"
for b in $bins; do cp "$dir/$b" "$stage/"; done
cp README.md LICENSE-MIT LICENSE-APACHE "$stage/"
out_abs="$(cd "$out" && pwd)"
( cd "$(dirname "$stage")"
  if [ "$kind" = zip ]; then
    if command -v 7z >/dev/null 2>&1; then 7z a -bd "$out_abs/seogo-$target.zip" "seogo-$target" >/dev/null
    else powershell -NoProfile -Command "Compress-Archive -Path 'seogo-$target' -DestinationPath '$out_abs/seogo-$target.zip' -Force"; fi
  else
    tar czf "$out_abs/seogo-$target.tar.gz" "seogo-$target"
  fi )
echo "$out_abs/seogo-$target.$kind"
