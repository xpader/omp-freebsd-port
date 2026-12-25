#!/bin/sh
# Build a self-contained oh-my-pi (omp) executable for FreeBSD.
#
# Clones the pinned oh-my-pi release, applies the FreeBSD patches from files/,
# builds the Rust native addon (pi_natives.<platform>.node) with napi-rs,
# embeds it together with the generated dashboard/export assets into the
# single-file CLI, and stages the result.
#
# Everything lands under work/ and stage/; both are safe to delete to rebuild
# from scratch. Steps are stamped and skipped when already done.
#
# Requirements: git, bun >= 1.4.4, rustup (the repo's rust-toolchain.toml pins
# a nightly toolchain), cmake, a C/C++ compiler, and the native libraries
# listed in the README.
#
# Overrides: WORK=, STAGE=, CACHE=, BUN=, CARGO_MIRROR=.

set -eu

ROOT=$(cd "$(dirname "$0")" && pwd)
REAL_HOME=${HOME:-/home/pader}
RUSTUP_HOME=${RUSTUP_HOME:-$REAL_HOME/.rustup}
if [ -d "$REAL_HOME/.cargo/bin" ]; then
  PATH="$REAL_HOME/.cargo/bin:$PATH"
  export PATH
fi
WORK=${WORK:-$ROOT/work}
STAGE=${STAGE:-$ROOT/stage}
CACHE=${CACHE:-$ROOT/distfiles/bun-cache}
STAMPS=$WORK/.stamps

# Pinned source.
OMP_TAG=v19.8.14
OMP_VERSION=${OMP_TAG#v}

case "$(uname -m)" in
  amd64) ARCH=x64 ;;
  aarch64) ARCH=arm64 ;;
  *) echo "error: unsupported machine architecture $(uname -m)" >&2; exit 1 ;;
esac
PLATFORM=freebsd-$ARCH

log() { printf '\n==> %s\n' "$*"; }
have() { [ -f "$STAMPS/$1" ]; }
done_step() { mkdir -p "$STAMPS"; : > "$STAMPS/$1"; }

version_ge() { # version_ge <have> <need>
  awk -v have="$1" -v need="$2" 'BEGIN {
    n = split(have, a, ".")
    m = split(need, b, ".")
    for (i = 1; i <= 3; i++) {
      ai = (i <= n ? a[i] + 0 : 0)
      bi = (i <= m ? b[i] + 0 : 0)
      if (ai > bi) exit 0
      if (ai < bi) exit 1
    }
    exit 0
  }'
}

# oh-my-pi requires bun >= 1.4.4 (the Rust rewrite) in engines.bun.
BUN=${BUN:-}
if [ -z "$BUN" ]; then
  for candidate in "$REAL_HOME/.local/apps/bun/1.4.4/bun" "$(command -v bun 2>/dev/null || true)"; do
    [ -n "$candidate" ] && [ -x "$candidate" ] || continue
    if version_ge "$("$candidate" --version 2>/dev/null || echo 0)" 1.4.4; then
      BUN=$candidate
      break
    fi
  done
fi
if [ -z "$BUN" ] || [ ! -x "$BUN" ]; then
  echo "error: bun >= 1.4.4 is required; set BUN=/path/to/bun" >&2
  exit 1
fi
if ! version_ge "$("$BUN" --version)" 1.4.4; then
  echo "error: $BUN is $("$BUN" --version), need >= 1.4.4" >&2
  exit 1
fi

# Package scripts call `bun` from PATH; make them all resolve to $BUN.
mkdir -p "$WORK/bin"
ln -sf "$BUN" "$WORK/bin/bun"

# Optional crates.io mirror. The repo's .cargo/config.toml points at
# rsproxy.cn; when that is unreachable set CARGO_MIRROR to a sparse index URL,
# e.g. CARGO_MIRROR=https://mirrors.ustc.edu.cn/crates.io-index/
if [ -n "${CARGO_MIRROR:-}" ]; then
  REAL_CARGO=$(command -v cargo)
  cat > "$WORK/bin/cargo" <<EOF
#!/bin/sh
exec "$REAL_CARGO" \\
  --config 'source.crates-io.replace-with="mirror"' \\
  --config 'source.mirror.registry="sparse+$CARGO_MIRROR"' "\$@"
EOF
  chmod +x "$WORK/bin/cargo"
fi
PATH="$WORK/bin:$PATH"
export PATH

# The repo's .cargo/config.toml sets CMAKE_GENERATOR=Ninja; FreeBSD has no ninja.
CMAKE_GENERATOR=${CMAKE_GENERATOR:-Unix Makefiles}
export CMAKE_GENERATOR

clone_pinned() { # clone_pinned <url> <dir> <rev>
  [ -d "$2/.git" ] && return 0
  log "cloning $1 at $3"
  rm -rf "$2"
  mkdir -p "$2"
  git -C "$2" init -q
  git -C "$2" remote add origin "$1"
  git -C "$2" fetch -q --depth 1 origin "$3"
  git -C "$2" checkout -q FETCH_HEAD
}

apply_patch() { # apply_patch <patch-file> <target-dir> <strip>
  log "patching $(basename "$1")"
  patch -N -p"$3" -d "$2" < "$1"
}

if ! have sources; then
  clone_pinned https://github.com/can1357/oh-my-pi.git "$WORK/oh-my-pi" "$OMP_TAG"
  done_step sources
fi

if ! have patches; then
  for p in "$ROOT"/files/patch-*; do
    apply_patch "$p" "$WORK/oh-my-pi" 0
  done
  done_step patches
fi

if ! have deps; then
  log "installing dependencies (bun install --ignore-scripts)"
  (cd "$WORK/oh-my-pi" &&
    env BUN_INSTALL_CACHE_DIR="$CACHE" "$BUN" install --ignore-scripts)

  # onnxruntime-node has no FreeBSD binary; bun skips it ("unsupported
  # platform"). Install a stub so optional tiny-model features degrade instead
  # of failing module resolution.
  log "installing the onnxruntime-node stub"
  mkdir -p "$WORK/oh-my-pi/node_modules/onnxruntime-node"
  printf '{"name":"onnxruntime-node","version":"0.0.0-stub","main":"index.js"}\n' \
    > "$WORK/oh-my-pi/node_modules/onnxruntime-node/package.json"
  printf 'module.exports = {};\n' \
    > "$WORK/oh-my-pi/node_modules/onnxruntime-node/index.js"
  done_step deps
fi

# The Rust native addon: N-API module with the grep/glob/pty/shell/ps/fs/etc.
# primitives. Upstream builds it with Bazel (which has no FreeBSD target);
# build it directly with napi-rs instead. Fat LTO release build: slow.
if ! have native; then
  log "building the native addon (napi-rs release, $PLATFORM)"
  (cd "$WORK/oh-my-pi" &&
    "$BUN" node_modules/@napi-rs/cli/dist/cli.js build \
      --manifest-path crates/natives/Cargo.toml \
      -o packages/natives/native --release --no-js)
  ADDON="$WORK/oh-my-pi/packages/natives/native/pi_natives.$PLATFORM.node"
  mv "$WORK/oh-my-pi/packages/natives/native/index.node" "$ADDON"
  (cd "$WORK/oh-my-pi" &&
    "$BUN" scripts/stamp-native-version.ts "packages/natives/native/pi_natives.$PLATFORM.node")
  # The regenerated index.d.ts comes from the FreeBSD build (desktop gated out);
  # keep the upstream declarations.
  (cd "$WORK/oh-my-pi" && git checkout -- packages/natives/native/index.d.ts)
  [ -f "$ADDON" ] || { echo "error: $ADDON not built" >&2; exit 1; }
  done_step native
fi

# The CLI: one executable embedding the native addon (zstd), the relay
# extension, the dashboard client, the export viewer and the docs index.
if ! have cli; then
  log "compiling the omp CLI ($PLATFORM)"
  (cd "$WORK/oh-my-pi" &&
    env BUN_INSTALL_CACHE_DIR="$CACHE" "$BUN" --cwd=packages/coding-agent run build)
  [ -f "$WORK/oh-my-pi/packages/coding-agent/dist/omp" ] ||
    { echo "error: CLI binary not built" >&2; exit 1; }
  done_step cli
fi

log "staging the binary"
mkdir -p "$STAGE"
cp "$WORK/oh-my-pi/packages/coding-agent/dist/omp" "$STAGE/omp.new"
chmod +x "$STAGE/omp.new"
mv -f "$STAGE/omp.new" "$STAGE/omp"
grep -aq "pi_natives.$PLATFORM.node" "$STAGE/omp" ||
  { echo "error: the $PLATFORM native addon is not embedded in $STAGE/omp" >&2; exit 1; }
echo "done: $STAGE/omp ($(uname -s) $ARCH, omp $OMP_VERSION)"
