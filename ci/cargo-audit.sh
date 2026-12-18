#!/usr/bin/env bash
# cargo audit with the advisory exceptions from deny.toml: one ignore list for both tools.
# Run from the repository root (the nightly security job installs cargo-audit 0.22.2 first).
set -euo pipefail
ignores=()
while IFS= read -r id; do
  id=${id%$'\r'}
  [ -n "$id" ] && ignores+=(--ignore "$id")
done < <(python3 - <<'PY'
import tomllib

with open("deny.toml", "rb") as f:
    deny = tomllib.load(f)
for entry in deny.get("advisories", {}).get("ignore", []):
    print(entry["id"])
PY
)
exec cargo audit "${ignores[@]}" "$@"
