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
SEOGO_STATE_DIR="$(mktemp -d)"; export SEOGO_STATE_DIR
scripts/package.sh "$t" tar.gz "$pkg" >/dev/null
( cd "$pkg" && if command -v sha256sum >/dev/null; then sha256sum seogo-* > SHA256SUMS; else shasum -a 256 seogo-* > SHA256SUMS; fi )
said="$(sh install.sh --base "$pkg" --dir "$dest")"
echo "$said"
is="$("$dest/seogo" --version)"
wanted="seogo $(sed -n 's/^version = "\(.*\)"\r*$/\1/p' Cargo.toml | head -n 1)"
[ "$is" = "$wanted" ] || { echo "the build has $is and not $wanted: build it first (cargo build --release)"; exit 1; }
# the line for this window works as it is printed
line="$(echo "$said" | sed -n 's/^  \(export PATH=.*\)$/\1/p')"
[ "$(eval "$line"; command -v seogo)" = "$dest/seogo" ] || { echo "the PATH line does not work: $line"; exit 1; }
if PATH="$dest:$PATH" sh install.sh --base "$pkg" --dir "$dest" | grep 'export PATH'; then echo "PATH told although it is there"; exit 1; fi
# another seogo is there: without a terminal the new one shows what it would do, and its command does it
printf 'x' >> "$dest/seogo"
was="$(cksum < "$dest/seogo")"
code=0; said="$(sh install.sh --base "$pkg" --dir "$dest")" || code=$?
[ "$code" = 3 ] && [ "$(cksum < "$dest/seogo")" = "$was" ] || { echo "installed without a yes ($code): $said"; exit 1; }
echo "$said" | grep -q '"origin": "not checked: it is from ' || { echo "the plan does not say who built it: $said"; exit 1; }
line="$(echo "$said" | sed -n 's/^ *"next": ".*After a yes: \(.*\)",*$/\1/p' | sed 's/\\"/"/g')"
eval "$line"
[ "$(cksum < "$dest/seogo")" != "$was" ] || { echo "the command of the plan does not install: $line"; exit 1; }
printf 'x' >> "$dest/seogo"
sh install.sh --base "$pkg" --dir "$dest" --program-only
[ "$(cksum < "$dest/seogo")" != "$was" ] || { echo "--program-only does not install"; exit 1; }
# an older one than the installed: refused, unless that is asked for
cat > "$dest/seogo" <<'END'
#!/bin/sh
echo "seogo 99.0.0"
END
chmod +x "$dest/seogo"
if said="$(sh install.sh --base "$pkg" --dir "$dest" --program-only 2>&1)"; then echo "an older version was installed: $said"; exit 1; fi
case "$said" in *"99.0.0 is installed"*--older*) ;; *) echo "it does not say why: $said"; exit 1 ;; esac
[ "$("$dest/seogo" --version)" = "seogo 99.0.0" ] || { echo "the newer one is gone"; exit 1; }
sh install.sh --base "$pkg" --dir "$dest" --program-only --older
[ "$("$dest/seogo" --version)" != "seogo 99.0.0" ] || { echo "--older does not install"; exit 1; }
# tamper: the installer must refuse
printf 'x' >> "$pkg/seogo-$t.tar.gz"
if sh install.sh --base "$pkg" --dir "$dest/bad" 2>/dev/null; then echo "bad checksum accepted"; exit 1; fi
[ ! -e "$dest/bad/seogo" ] || { echo "installed despite bad checksum"; exit 1; }
echo "installer test ok"
