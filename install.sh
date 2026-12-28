#!/usr/bin/env sh
# seogo installer for macOS and Linux. No root needed.
#
#   curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
#   sh install.sh [--version v0.1.0] [--dir ~/.local/bin] [--base URL_OR_DIR] [--program-only] [--older]
#
# Downloads seogo-<target>.tar.gz and SHA256SUMS from GitHub Releases (or from
# --base, which may be a local folder), verifies the checksum and, when `gh` is
# there and logged in, who built it, and installs the binary into --dir (default:
# $SEOGO_INSTALL_DIR or ~/.local/bin).
# When a seogo is installed there already, the new one takes over (`seogo update`):
# it shows what it does, asks, and restarts the servers of this computer. Without a
# terminal it installs nothing, prints the plan and the command that carries it out,
# and ends with 3. --program-only replaces the program and nothing else.
# An older version than the installed one is refused where the servers would not be
# asked (--program-only, and versions before 0.5.0), unless --older is given.
# The macOS binaries are built for each release but not tested.
set -eu

version="${SEOGO_VERSION:-latest}"
dir="${SEOGO_INSTALL_DIR:-$HOME/.local/bin}"
releases=https://github.com/cellaxon/seogo/releases
base="${SEOGO_BASE_URL:-$releases}"
only=
older=
while [ $# -gt 0 ]; do
  case "$1" in
    --version) version="$2"; shift 2 ;;
    --dir) dir="$2"; shift 2 ;;
    --base) base="$2"; shift 2 ;;
    --program-only) only=1; shift ;;
    --older) older=1; shift ;;
    -h|--help) sed -n '2,19p' "$0"; exit 0 ;;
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

# fails when the archive is not what the release workflow built for this version
origin() {
  if [ "$base" != "$releases" ] || [ "$version" = latest ]; then echo "not checked: it is from $base"; return; fi
  command -v gh >/dev/null 2>&1 || { echo "not checked: that needs gh, the GitHub command line"; return; }
  gh auth status --hostname github.com >/dev/null 2>&1 || { echo "not checked: gh is not logged in"; return; }
  repo="${releases#https://github.com/}"; repo="${repo%/releases}"
  for _ in 1 2; do
    if said="$(gh attestation verify "$tmp/$asset" --repo "$repo" --signer-workflow "$repo/.github/workflows/release.yml" --source-ref "refs/tags/$version" 2>&1)"; then
      echo "checked: built by the release workflow of GitHub for this version"; return
    fi
  done
  echo "gh attestation verify did not accept the downloaded file, so nothing was installed: $said" >&2
  return 1
}

if [ "$version" = latest ] && [ "$base" = "$releases" ] && command -v curl >/dev/null 2>&1; then
  # by its name, so that both files are of the same release
  at="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$releases/latest")"
  case "${at##*/}" in v[0-9]*) version="${at##*/}" ;; *) echo "$releases/latest names no version ($at)" >&2; exit 1 ;; esac
fi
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
who="$(origin)"
echo "seogo: checksum ok; who built it: $who"
# (the plan of `seogo update` shows it)
export SEOGO_UPDATE_ORIGIN="$who"

tar xzf "$tmp/$asset" -C "$tmp"
fresh="$tmp/seogo-$target/seogo"
here=
if [ -e "$dir/seogo" ] || [ -e "$dir/.seogo-update/run.json" ]; then here=1; fi
# is version $1 lower than $2? A pre-release is lower than its release.
lower() {
  awk -v a="$1" -v b="$2" 'BEGIN {
    sub(/\+.*/, "", a); sub(/\+.*/, "", b)
    x = split(a, p, /[.-]/); y = split(b, q, /[.-]/)
    for (i = 1; i <= 3; i++) if (p[i] + 0 != q[i] + 0) exit !(p[i] + 0 < q[i] + 0)
    exit !(x > 3 && y == 3)
  }'
}
can=1
case "$("$fresh" --version)" in "seogo 0."[0-4].*) can= ;; esac
if [ -n "$here" ] && [ -n "$can" ] && [ -z "$only" ]; then
  # the input of `curl | sh` is this script: the question goes to the terminal
  code=0
  if [ -t 1 ] && (: </dev/tty) 2>/dev/null; then "$fresh" update --from "$tmp" --into "$dir" </dev/tty || code=$?
  else "$fresh" update --from "$tmp" --into "$dir" </dev/null || code=$?; fi
  [ "$code" != 3 ] || echo "seogo: nothing was installed yet, see above" >&2
  [ "$code" = 0 ] || exit "$code"
else
  has="$("$dir/seogo" --version 2>/dev/null || true)"; has="${has#seogo }"
  gets="$("$fresh" --version)"; gets="${gets#seogo }"
  if [ -z "$older" ] && [ -n "$has" ] && lower "$gets" "$has"; then
    echo "seogo: seogo $has is installed, and this is the older $gets: nothing was installed. The servers of this computer would get it at their next start," >&2
    echo "  whether or not it can read their folders. To go back: \"$dir/seogo\" update --back, or see" >&2
    echo "  https://github.com/cellaxon/seogo/blob/main/docs/release-checklist.md#3-go-back. To install it all the same: --older" >&2
    exit 1
  fi
  mkdir -p "$dir"
  cp "$fresh" "$dir/seogo.new"
  chmod +x "$dir/seogo.new"
  mv -f "$dir/seogo.new" "$dir/seogo"
fi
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
    echo "  echo 'export PATH=\"$dir:\$PATH\"' >> \"$rc\""
    echo "seogo: programs that were open before, like Orca, know seogo after a restart; until then its full path works there: \"$dir/seogo\"" ;;
esac
[ "$os" != Darwin ] || echo "seogo: note: the macOS build is not tested; please report what fails"
[ -n "$here" ] || echo "next: seogo init my-team      makes a folder for your team and sets this computer up for it"
