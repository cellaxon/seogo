#!/bin/sh
# Run a part of the tests: CI runs the parts next to each other, on a machine each.
#
#   scripts/test-part.sh <part>[,<part>...]|all [arguments of the tests, e.g. --list]
#
# The parts are sync, receive, rename, accept and rest. `rest` is whatever no other
# part names: a new file in tests/ is in it by itself, and a name below that no test
# has any more is an error.
set -eu
cd "$(dirname "$0")/.."

# the slowest ones; each about as long as `rest`
sync="sync"
receive="receive private"
rename="node_rename memory_export undo saver"
accept="accept update flush server"

parts=${1:?which part: sync, receive, rename, accept, rest or all}
shift

# (as cargo finds them; one that Cargo.toml adds would not be seen here)
if grep -q '^\[\[test\]\]\|^autotests' Cargo.toml; then echo "scripts/test-part.sh does not know tests that Cargo.toml names" >&2; exit 1; fi
there=$(ls tests/*.rs tests/*/main.rs 2>/dev/null | sed 's|/main\.rs$||; s|\.rs$||; s|^tests/||')
named=$(printf '%s\n' $sync $receive $rename $accept)
gone=$(echo "$named" | grep -vxF -- "$there") || true
[ -z "$gone" ] || { echo "scripts/test-part.sh names tests that are not there:" $gone >&2; exit 1; }
twice=$(echo "$named" | sort | uniq -d)
[ -z "$twice" ] || { echo "scripts/test-part.sh has more than one part with:" $twice >&2; exit 1; }
left=$(echo "$there" | grep -vxF -- "$named") || true

tests() {
  names=
  for t in "$@"; do names="$names --test $t"; done
  echo "$names"
}
which= doc=
for part in $(echo "$parts" | tr , ' '); do
  case $part in
    sync) which="$which $(tests $sync)" ;;
    receive) which="$which $(tests $receive)" ;;
    rename) which="$which $(tests $rename)" ;;
    accept) which="$which $(tests $accept)" ;;
    rest) which="$which --lib --bins --examples $(tests $left)"; doc=yes ;;
    all) [ "$parts" = all ] || { echo "\"all\" stands alone" >&2; exit 2; } ;;
    *) echo "no part \"$part\"" >&2; exit 2 ;;
  esac
done

# (a failure does not hide those of the files after it)
code=0
run() { cargo test --locked --no-fail-fast "$@" || code=1; }
run $which -- "$@"
[ -z "$doc" ] || run --doc -- "$@"
exit $code
