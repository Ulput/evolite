#!/usr/bin/env bash
# Called only from the reviewed reference checkout on a disposable Ubuntu runner.
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin
work=$(mktemp -d)
image=
cleanup() {
  local rc=$?
  trap - EXIT INT TERM
  if [[ -n "$image" ]]; then
    docker rm -f "$build" >/dev/null 2>&1 || true
    docker image rm "$image" >/dev/null || rc=1
  fi
  rm -rf -- "$work" || rc=1
  echo "regtest EXIT=$rc"
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 2' INT TERM

[[ "${RUN_ID:-}" =~ ^[0-9]+-[0-9]+$ ]] || { echo "BLOCKED run identifier"; exit 2; }
build=core-build-$RUN_ID
target=$(realpath ../candidate)
bundle=$PWD/ci/core-trust
mkdir "$work/assets"
python3 -I -S -B ci/reliability/core-fetch.py "$work/assets" "$bundle" \
  "$TRUST_REVISION" "$TARGET_SHA" "$RUN_ID" "$MODE"

# No PR commands on the host. Mount only runner system tools, a clean toolchain
# and a read-only checkout. The build has no access to the node.
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends clang libx11-dev libxcursor-dev \
  libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev
(umask 022; "$HOME/.cargo/bin/rustup" toolchain install 1.99.1 --profile minimal)
toolchain=$(dirname "$(dirname "$("$HOME/.cargo/bin/rustup" which --toolchain 1.99.1 rustc)")")
mkdir -p "$work/root/tmp" "$work/root/etc" "$work/root/bin" "$work/root/home"
chmod 1777 "$work/root/tmp" "$work/root/home"
printf 'runner:x:65534:65534:runner:/home:/bin/bash\n' > "$work/root/etc/passwd"
chmod 755 "$work/root" "$work/root/etc" "$work/root/bin"
chmod 644 "$work/root/etc/passwd"
image=$(tar -C "$work/root" -cf - . | docker import -)
[[ "$image" =~ ^sha256:[0-9a-f]{64}$ ]] || exit 2
mkdir "$work/output"
chmod 777 "$work/output"
# Only the disposable builder can fetch build dependencies. No host cache or
# Docker socket. Its stdout, compiler messages and inputs never enter job logs.
docker run -i --rm --name "$build" --pull=never --user=65534:65534 --cap-drop=ALL \
  --security-opt=no-new-privileges --pids-limit=1024 --log-driver=none \
  -v /usr/bin:/bin:ro -v /usr/bin:/usr/bin:ro -v /usr/lib:/usr/lib:ro \
  -v /usr/include:/usr/include:ro -v /usr/share:/usr/share:ro \
  -v /lib:/lib:ro -v /lib64:/lib64:ro -v /etc/ssl/certs:/etc/ssl/certs:ro \
  -v "$toolchain:/rust:ro" -v "$target:/source:ro" -v "$work/output:/output" \
  -e PATH=/rust/bin:/usr/bin:/bin -e HOME=/home -e CARGO_INCREMENTAL=0 \
  -e CARGO_TARGET_DIR=/tmp/target \
  -w /source "$image" /bin/bash -seu >/dev/null 2>&1 <<'BUILD' ||
set -o pipefail
git config --global --add safe.directory /source
mkdir -p /tmp/target
curl -q -fsSL --retry 3 'https://github.com/protocolbuffers/protobuf/releases/download/v32.0/protoc-32.0-linux-x86_64.zip' -o /tmp/protoc.zip
unzip -q /tmp/protoc.zip -d /tmp/protoc
export PROTOC=/tmp/protoc/bin/protoc
curl -q -fsSL --retry 3 'https://github.com/dashpay/tenderdash/archive/v1.8.0.zip' -o /tmp/target/tenderdash-v1.8.0.zip
cargo test --workspace --lib --locked -j 2 --no-run --message-format=json > /tmp/units
python3 -I -S -B - <<'PY'
import json, pathlib, shutil
with open('/tmp/units') as stream:
    items = [j['executable'] for j in map(json.loads, stream)
             if j['reason'] == 'compiler-artifact' and j['target']['name'] == 'evolite_chain'
             and j['target']['kind'] == ['lib'] and j['profile']['test'] and j['executable']]
binary, = items
assert pathlib.Path(binary).resolve().parent == pathlib.Path('/tmp/target/debug/deps')
shutil.copyfile(binary, '/output/worker')
PY
BUILD
  { echo "BLOCKED candidate build"; exit 2; }
binary=$work/output/worker
[[ -f "$binary" && ! -L "$binary" && -s "$binary" ]] || exit 2
cp -- "$binary" "$work/probe"
chmod 555 "$work/probe"
sha=$(sha256sum "$work/probe" | cut -d' ' -f1)
rc=0
for profile in native shared; do
  attempt=$RUN_ID-$profile
  code=0
  python3 -I -S -B ci/reliability/dashcore/run.py \
    --assets "$work/assets" --bundle "$work/bundle" \
    --trust-revision "$TRUST_REVISION" --target-root "$target" --sha "$TARGET_SHA" \
    --mode "$MODE" --run "$attempt" --require-valid-nodes --require-shares \
    --profile "$profile" --worker "$work/probe" --worker-sha256 "$sha" --image "$image" || code=$?
  echo "profile=$profile EXIT=$code"
  if [[ $code == 1 ]]; then rc=1; elif [[ $code != 0 && $rc == 0 ]]; then rc=2; fi
done
exit "$rc"
