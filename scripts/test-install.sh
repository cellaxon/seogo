#!/usr/bin/env sh
# Local installer test: package the release build, install it into a temp
# folder through install.sh (checksum verified), and refuse a bad checksum.
set -eu
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) t=x86_64-unknown-linux-gnu ;; Linux-aarch64) t=aarch64-unknown-linux-gnu ;;
  Darwin-arm64) t=aarch64-apple-darwin ;; Darwin-x86_64) t=x86_64-apple-darwin ;;
  *) echo "unsupported"; exit 1 ;;
esac
pkg="$(mktemp -d)"; dest="$(mktemp -d)"
scripts/package.sh "$t" tar.gz "$pkg" >/dev/null
( cd "$pkg" && if command -v sha256sum >/dev/null; then sha256sum seogo-* > SHA256SUMS; else shasum -a 256 seogo-* > SHA256SUMS; fi )
sh install.sh --base "$pkg" --dir "$dest"
"$dest/seogo" --version
# tamper: the installer must refuse
printf 'x' >> "$pkg/seogo-$t.tar.gz"
if sh install.sh --base "$pkg" --dir "$dest/bad" 2>/dev/null; then echo "bad checksum accepted"; exit 1; fi
[ ! -e "$dest/bad/seogo" ] || { echo "installed despite bad checksum"; exit 1; }
echo "installer test ok"
