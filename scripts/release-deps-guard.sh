#!/usr/bin/env bash
# The release carries none of dpp's test-only packages (the customer, 2026-11-20) — with one
# exception (the customer, 2026-11-28, PV15; architect FEAT-0038-V1-module-r1.md «PV15»):
# dash-sdk v5.1 turns dpp's `validation` on itself (upstream #5809, DashPay's private contact
# requests), so `jsonschema` may be in the release tree through `dash-sdk → dpp` and nothing else.
# cargo-deny (deny.toml, TECH-quality-stage1) checks the rest of this exception on the same six
# targets: jsonschema held by dpp alone ([bans] deny wrappers) and with `draft202012` only
# ([[bans.features]] exact). This guard keeps what deny cannot say. Red, on any release target:
#   - dpp's `validation` / `json-schema-validation` / `jsonschema` features turned on by anything
#     but dash-sdk and dpp's own features (any crate of ours with dpp/validation in its normal
#     dependencies is red);
#   - `reqwest`, `hyper`, `ureq`, `native-tls`, `rustls` or `openssl` under `jsonschema`;
#   - the UI kit's `test-hooks` feature (evolite-ui-kit), which only evolite-ui's tests turn on.
# On each dash-sdk upgrade: if the release tree loses jsonschema, the guard says so — take the
# exception out then (the rule is back to «did not match»).
set -uo pipefail
TARGETS="x86_64-pc-windows-msvc aarch64-pc-windows-msvc x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-apple-darwin"
red=0
fail() {
    echo "$t: $1"
    [ -n "${2:-}" ] && echo "$2"
    red=1
}
tree() {
    cargo tree -p evolite-ui -e normal,build --target "$t" --locked --prefix depth "$@" 2>&1
}
for t in ${1:-$TARGETS}; do
    # The UI kit's test hooks (one language per thread, the clipboard muted) are for tests only.
    out=$(tree -e features -i evolite-ui-kit --depth 1) || { fail "cargo tree failed" "$out"; continue; }
    if echo "$out" | grep -q 'evolite-ui-kit feature "test-hooks"'; then
        fail "the UI kit's test-hooks feature is in the release build" "$out"
    fi
    # Whether jsonschema is still in the release tree (which version and holder: deny.toml).
    out=$(tree -i jsonschema --depth 1) || {
        if echo "$out" | grep -q "did not match any packages"; then
            echo "$t: no jsonschema in the release build — the PV15 exception can go (here and in deny.toml)"
        else
            fail "cargo tree failed" "$out"
        fi
        continue
    }
    # Who turns dpp's validation on: dash-sdk, and dpp's features one from another.
    out=$(tree -e features -i dpp --depth 2 --no-dedupe) || { fail "cargo tree failed" "$out"; continue; }
    parents=$(echo "$out" | awk '/^1/{p=($0 ~ /^1dpp feature "(validation|json-schema-validation|jsonschema)"$/)} p && /^2/')
    others=$(echo "$parents" | grep -v -E '^2dpp feature "|^2dash-sdk v5\.1\.0 ')
    [ -z "$others" ] || fail "dpp's validation turned on by something other than dash-sdk" "$others"
    echo "$parents" | grep -q '^2dash-sdk v5\.1\.0 ' || fail "dpp's validation is on, but not from dash-sdk" "$parents"
    # Nothing of the network under jsonschema.
    out=$(cargo tree -p "jsonschema@0.18.0" -e normal,build --target "$t" --locked --prefix none 2>&1) || { fail "cargo tree failed" "$out"; continue; }
    net=$(echo "$out" | grep -E -i '^(reqwest|hyper|ureq|native-tls|rustls|openssl) ' | sort -u)
    [ -z "$net" ] || fail "network or TLS under jsonschema" "$net"
done
[ $red = 0 ] && echo "release deps: ok (jsonschema only through dash-sdk → dpp)"
exit $red
