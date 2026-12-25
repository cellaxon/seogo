#!/usr/bin/env sh
# seogo installer for macOS and Linux. No root needed.
#
#   curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
#   sh install.sh [--version v0.1.0] [--dir ~/.local/bin] [--base URL_OR_DIR]
#
# Downloads seogo-<target>.tar.gz and SHA256SUMS from GitHub Releases (or from
# --base, which may be a local folder), verifies the checksum, and installs the
# binary into --dir (default: $SEOGO_INSTALL_DIR or ~/.local/bin).
# The macOS binaries are built for each release but not tested.
set -eu

version="${SEOGO_VERSION:-latest}"
dir="${SEOGO_INSTALL_DIR:-$HOME/.local/bin}"
base="${SEOGO_BASE_URL:-https://github.com/cellaxon/seogo/releases}"
while [ $# -gt 0 ]; do
  case "$1" in
    --version) version="$2"; shift 2 ;;
    --dir) dir="$2"; shift 2 ;;
    --base) base="$2"; shift 2 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "unknown option $1" >&2; exit 2 ;;
  esac
done

os="$(uname -s)"; arch="$(uname -m)"
case "$os" in
  Linux) os_t=unknown-linux-gnu ;;
  Darwin) os_t=apple-darwin ;;
  *) echo "unsupported OS $os (use install.ps1 on Windows)" >&2; exit 1 ;;
esac
case "$arch" in
  x86_64|amd64) arch_t=x86_64 ;;
  arm64|aarch64) arch_t=aarch64 ;;
  *) echo "unsupported CPU $arch" >&2; exit 1 ;;
esac
target="$arch_t-$os_t"
asset="seogo-$target.tar.gz"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fetch() { # fetch <name> <dest>
  if [ -d "$base" ]; then cp "$base/$1" "$2"; return; fi
  if [ "$version" = latest ]; then url="$base/latest/download/$1"; else url="$base/download/$version/$1"; fi
  if command -v curl >/dev/null 2>&1; then curl -fsSL "$url" -o "$2"
  else wget -qO "$2" "$url"; fi
}

echo "seogo: downloading $asset ($version)"
fetch "$asset" "$tmp/$asset"
fetch SHA256SUMS "$tmp/SHA256SUMS"

# fixed-string match on the file name column (a `.` in the name is not a wildcard)
expected="$(awk -v a="$asset" '{ f = $2; sub(/^\*/, "", f); if (f == a) { print $1; exit } }' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || { echo "no checksum for $asset in SHA256SUMS" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
else actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"; fi
if [ "$expected" != "$actual" ]; then
  echo "checksum mismatch for $asset: expected $expected, got $actual" >&2
  exit 1
fi
echo "seogo: checksum ok"

tar xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$dir"
cp "$tmp/seogo-$target/seogo" "$dir/seogo.new"
chmod +x "$dir/seogo.new"
mv -f "$dir/seogo.new" "$dir/seogo"
echo "seogo: installed $("$dir/seogo" --version) to $dir/seogo"
case ":$PATH:" in
  *":$dir:"*) ;;
  *)
    # the settings of the shell are the user's: seogo only says what to add
    case "${SHELL:-}" in
      */zsh) rc="$HOME/.zshrc" ;;
      */bash) rc="$HOME/.bashrc"; [ "$os" != Darwin ] || rc="$HOME/.bash_profile" ;;
      *) rc="$HOME/.profile" ;;
    esac
    echo "seogo: this shell does not find seogo yet. Paste the first line for this window, and the second for those you open later:"
    echo "  export PATH=\"$dir:\$PATH\""
    echo "  echo 'export PATH=\"$dir:\$PATH\"' >> \"$rc\"" ;;
esac
[ "$os" != Darwin ] || echo "seogo: note: the macOS build is not tested; please report what fails"
echo "next: seogo init my-team      makes a folder for your team and sets this PC up for it"
