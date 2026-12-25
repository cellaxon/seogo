#!/bin/sh
# Run one part of the tests: CI runs the parts of Windows next to each other.
#
#   scripts/test-part.sh sync|accept|rest|all [arguments of the tests, e.g. --list]
#
# `rest` is whatever no other part names: a new file in tests/ is in it by
# itself, and a name below that no test has any more is an error.
set -eu
cd "$(dirname "$0")/.."

# the slowest ones; about as long as `rest` each
sync="sync"
accept="accept update"

part=${1:?which part: sync, accept, rest or all}
shift

# (as cargo finds them; one that Cargo.toml adds would not be seen here)
if grep -q '^\[\[test\]\]\|^autotests' Cargo.toml; then echo "scripts/test-part.sh does not know tests that Cargo.toml names" >&2; exit 1; fi
there=$(for f in tests/*.rs tests/*/main.rs; do
  case $f in *'*'*) ;; */main.rs) basename "${f%/main.rs}" ;; *) basename "$f" .rs ;; esac
done)
has() { printf '%s\n' "$2" | grep -qx -- "$1"; }
for t in $sync $accept; do
  has "$t" "$there" || { echo "scripts/test-part.sh names the test \"$t\", which is not there" >&2; exit 1; }
done

tests() {
  names=
  for t in "$@"; do names="$names --test $t"; done
  echo "$names"
}
named=$(printf '%s\n' $sync $accept)
left=$(for t in $there; do has "$t" "$named" || echo "$t"; done)

# (a failure does not hide those of the files after it)
code=0
run() { cargo test --locked --no-fail-fast "$@" || code=1; }
case $part in
  sync) run $(tests $sync) -- "$@" ;;
  accept) run $(tests $accept) -- "$@" ;;
  rest)
    run --lib --bins --examples $(tests $left) -- "$@"
    run --doc -- "$@"
    ;;
  all) run -- "$@" ;;
  *) echo "no part \"$part\"" >&2; exit 2 ;;
esac
exit $code
