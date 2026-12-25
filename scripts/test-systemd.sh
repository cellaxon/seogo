#!/bin/sh
# Try `seogo setup` with the real systemd of this user: a made-up folder, its own
# tokens and state, and a unit named after the folder. Only what it made is removed.
#   sh scripts/test-systemd.sh <path of a seogo for Linux> [<folder with the archive of an older release and its SHA256SUMS>]
# With the folder it also goes to that version and back with `seogo update`.
# Needs systemd for the user, curl and git.
set -eu
given=$(realpath "$1")
older=${2:+$(realpath "$2")}
systemctl --user show --property=Version >/dev/null || { echo "systemd does not answer for this user: not run"; exit 2; }
dir=$(mktemp -d /tmp/seogo-systemd-test-XXXXXX)
mkdir "$dir/bin"; cp "$given" "$dir/bin/seogo"; exe="$dir/bin/seogo"
ws="$dir/seogo-systemd-test \$HOME 5%"
unit=""
end() {
    if [ -n "$unit" ]; then
        systemctl --user disable --now "$unit" 2>/dev/null || true
        rm -f "$HOME/.config/systemd/user/$unit" "$HOME/.config/systemd/user/$unit.d/override.conf"
        [ ! -d "$HOME/.config/systemd/user/$unit.d" ] || rmdir "$HOME/.config/systemd/user/$unit.d"
        systemctl --user daemon-reload
        systemctl --user reset-failed "$unit" 2>/dev/null || true
    fi
    rm -rf "$dir"
}
trap end EXIT
fail() { echo "FAILED: $*"; [ -z "$unit" ] || journalctl --user -u "$unit" -n 20 --no-pager || true; exit 1; }
ok() { echo "ok: $*"; }

export SEOGO_CONFIG_DIR="$dir/config" SEOGO_STATE_DIR="$dir/state" SEOGO_LOG_DIR="$dir/logs"
mkdir -p "$ws"
port=$(( 20000 + $$ % 20000 ))
"$exe" --workspace "$ws" init --preset notes --access memory --memory markdown --port $port </dev/null >/dev/null
seogo() { "$exe" --workspace "$ws" "$@"; }

seogo setup > "$dir/plan.json"
grep -q '"text"' "$dir/plan.json" || fail "the plan shows the unit"
[ -z "$(ls "$HOME/.config/systemd/user/" 2>/dev/null | grep 'seogo-seogo-systemd-test' || true)" ] || fail "the plan wrote a unit"
ok "the plan shows the unit and writes nothing"

seogo setup --apply --yes > "$dir/apply.json" || { cat "$dir/apply.json"; fail "setup --apply"; }
unit=$(ls "$HOME/.config/systemd/user/" | grep '^seogo-seogo-systemd-test.*\.service$')
[ "$(systemctl --user is-active "$unit")" = active ] && [ "$(systemctl --user is-enabled "$unit")" = enabled ] || fail "active and enabled"
seogo status | grep -q '"ok":true' || fail "status"
ls "$dir"/state/*.start.json >/dev/null || fail "the server uses the state folder of the terminal"
ok "the server runs, is enabled and has the folders of the terminal ($unit)"

seogo setup | grep -q '"would"' && fail "nothing is left to do"
ok "a second setup has nothing to do"

# an MCP client that listens
url="http://127.0.0.1:$port/mcp/$(seogo token | grep -o '/mcp/[^" ]*' | head -1 | cut -c6-)"
session=$(curl -s -D - -o /dev/null -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' "$url" \
    -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' \
    | tr -d '\r' | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p')
[ -n "$session" ] || fail "an MCP session"
curl -sN -H 'Accept: text/event-stream' -H "Mcp-Session-Id: $session" "$url" >/dev/null 2>&1 &
sleep 1
begun=$(date +%s)
systemctl --user stop "$unit"
took=$(( $(date +%s) - begun ))
[ $took -le 12 ] || fail "the server took $took s to end"
[ "$(systemctl --user is-active "$unit")" = inactive ] || fail "ended without an error: $(systemctl --user is-active "$unit")"
ok "the server ends in $took s while a client listens"

seogo setup --apply --yes >/dev/null || fail "setup starts it again"
[ "$(systemctl --user is-active "$unit")" = active ] || fail "active again"
ok "setup starts a server that was stopped"

listen() { # a client that listens, to the end of the server
    session=$(curl -s -D - -o /dev/null -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' "$url" \
        -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' \
        | tr -d '\r' | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p')
    [ -n "$session" ] || fail "an MCP session"
    curl -sN -H 'Accept: text/event-stream' -H "Mcp-Session-Id: $session" "$url" >/dev/null 2>&1 &
    sleep 1
}
if [ -n "$older" ]; then
    new=$("$exe" --version | cut -d' ' -f2)
    # as `systemctl edit` does: the server has another state folder than its unit file says
    state2="$dir/state 2 \$HOME 5%"
    mkdir -p "$state2" "$HOME/.config/systemd/user/$unit.d"
    printf '[Service]\nEnvironment="SEOGO_STATE_DIR=%s"\n' "$(echo "$state2" | sed 's/%/%%/g')" > "$HOME/.config/systemd/user/$unit.d/override.conf"
    systemctl --user daemon-reload
    systemctl --user restart "$unit"
    seogo2() { SEOGO_STATE_DIR="$state2" "$exe" --workspace "$ws" "$@"; }
    for _ in 1 2 3 4 5 6 7 8 9 10; do seogo2 status | grep -q '"ok":true' && break; sleep 1; done
    for step in "--from $older" --back; do
        listen
        was=$(systemctl --user show "$unit" --property=MainPID --value)
        # (the program of the newer version does both: an older one may not have the command)
        by="$dir/state/programs/$new/seogo"; [ -x "$by" ] || by="$exe"
        # shellcheck disable=SC2086
        "$by" update --into "$dir/bin" $step --yes > "$dir/update.json" 2> "$dir/update.txt" </dev/null || { cat "$dir/update.json" "$dir/update.txt"; fail "update $step"; }
        now=$("$exe" --version | cut -d' ' -f2)
        seogo2 status | grep -q "\"version\":\"$now\"" || fail "the server has $now"
        [ "$(systemctl --user is-active "$unit")" = active ] && [ "$(systemctl --user show "$unit" --property=MainPID --value)" != "$was" ] || fail "a new process"
        ok "seogo update $step: $now runs with the settings of systemctl edit, while a client listened"
    done
    [ "$now" = "$new" ] || fail "back to $new, not $now"
fi

echo '# mine' >> "$HOME/.config/systemd/user/$unit"
seogo setup | grep -q 'kept as it is' || fail "a changed unit is told"
grep -q '# mine' "$HOME/.config/systemd/user/$unit" || fail "a changed unit is kept"
ok "a changed unit is kept"
echo "all ok"
