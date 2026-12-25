# oh-my-pi on FreeBSD

Build scripts and patches to produce a **self-contained [oh-my-pi](https://github.com/can1357/oh-my-pi)
(omp) executable for FreeBSD**, built from the upstream sources of a pinned
release. The result is a single self-contained binary with the Rust native
addon (`pi_natives.freebsd-<arch>.node`, zstd-compressed inside the binary),
the dashboard client, the export viewer and the docs index all embedded — the
same artifact shape as the official Linux/macOS builds.

oh-my-pi does not support FreeBSD upstream and publishes no FreeBSD binaries;
its native build also moved to Bazel, which has no FreeBSD target. This repo
is the gap filler: it builds a pinned release on a FreeBSD machine with the
tools listed below, and its `files/` are kept in FreeBSD port style.

Current pin: **oh-my-pi v19.8.14** (Bun 1.4.4, Rust `nightly-2026-12-14`).

## Quick start

```sh
sh build.sh
./stage/omp --version
```

Requirements:

| tool | version | notes |
|------|---------|-------|
| FreeBSD | 14+ | tested on 15.1-RELEASE amd64 |
| git | any | |
| bun | >= 1.4.4 | the Rust-rewrite runtime; `packages/coding-agent/package.json` refuses to start below `engines.bun`. `build.sh` looks at `$BUN`, then `~/.local/apps/bun/1.4.4/bun`, then `bun` in `PATH`. The official FreeBSD build is installed by `curl -fsSL https://bun.sh/install \| bash` |
| rustup + cargo | nightly (pinned by `rust-toolchain.toml`, v19.8.14 → `nightly-2026-12-14`) | `rustup` installs the pinned toolchain on the first cargo run. If `static.rust-lang.org` is slow/unreachable, set `RUSTUP_DIST_SERVER=https://mirrors.ustc.edu.cn/rust-static` |
| cmake, C/C++ compiler | system (`cc`, `c++`) | the repo's `.cargo/config.toml` sets `CMAKE_GENERATOR=Ninja`; FreeBSD has no ninja by default, so `build.sh` exports `CMAKE_GENERATOR="Unix Makefiles"` |
| native libraries | `cairo pango libjpeg-turbo giflib librsvg2 ImageMagick` | `pkg install cairo pango libjpeg-turbo giflib librsvg2 ImageMagick` |
| crates.io access | | the repo's `.cargo/config.toml` uses the rsproxy.cn mirror. When it returns 502/504, set `CARGO_MIRROR=https://mirrors.ustc.edu.cn/crates.io-index/` and `build.sh` wraps cargo with that sparse mirror |

No `node` is needed: the napi-rs CLI is run with bun.

Disk: ~10 GB free for `work/` and the Rust build tree. The native addon is a
**fat LTO** release build (`lto=fat`, `codegen-units=1`) and takes about
50 minutes on 4 cores; the remaining steps take a few minutes. Steps are
stamped in `work/.stamps/`; delete a stamp (or `work/`) to redo a step.

Runtime: install `ripgrep`/`fd` etc. as you like; omp also has its own
embedded `grep`/`glob` in the native addon. If you are behind a proxy, export
`HTTPS_PROXY` before running `omp`.

Install the binary wherever you like, e.g. `cp stage/omp ~/.local/bin/omp`.

## What the build does

1. Shallow-clones oh-my-pi at `OMP_TAG` (v19.8.14) into `work/oh-my-pi`.
2. Applies the patches from `files/` with `patch -N -p0`.
3. Runs `bun install --ignore-scripts` and installs an `onnxruntime-node`
   stub (the npm package has no FreeBSD build; bun skips it, and the binary
   marks it external).
4. Builds the native addon directly with napi-rs (bypassing Bazel):
   `node_modules/@napi-rs/cli/dist/cli.js build --manifest-path crates/natives/Cargo.toml -o packages/natives/native --release --no-js`,
   renames `index.node` to `pi_natives.freebsd-<arch>.node`, stamps it with
   `scripts/stamp-native-version.ts`, and restores the upstream
   `packages/natives/native/index.d.ts` (the FreeBSD build has `desktop` gated
   out, so the regenerated declarations would lose those types).
5. Compiles the CLI with `bun --cwd=packages/coding-agent run build`
   (`scripts/build-binary.ts` → `compileCodingAgent`), which embeds the addon,
   the browser-relay extension, the stats dashboard client, the export viewer
   and the docs index into `packages/coding-agent/dist/omp`.
6. Copies the binary to `stage/omp` and checks the embedded addon name.

## The patches in `files/`

| file | purpose |
|------|---------|
| `patch-crates_shell_src_proctree.rs` | **FreeBSD process platform module** (`kinfo_proc` sysctl: from_pid/children/descendants/parent_pid/args/kill/group_id/status, identity pinned by `ki_start`; kqueue `EVFILT_PROC/NOTE_EXIT` exit wait) |
| `patch-crates_shell_src_sys_proc.rs` | FreeBSD process table (`list`/`info`/`now`/`signal_pinned`) for omp-shell |
| `patch-crates_builtins_src_proc_snapshot.rs` | FreeBSD `ProcInfo` + `threads_by_pid` (ps/top/pgrep/pkill/pidwait) and the `proc_sys` sysctl primitives (`cmdline`, `env_value`); enables the `HostProcesses`/`ChainNode` cfg gates |
| `patch-crates_builtins_src_lib.rs` | export `proc_sys` on FreeBSD |
| `patch-crates_builtins_src_ps.rs` | total memory from `hw.physmem` on FreeBSD |
| `patch-crates_builtins_src_rsync_matcher.rs` | use `ENOATTR` instead of `ENODATA` |
| `patch-crates_builtins_src_rsync_transport_tcp_sock_unix.rs` | `getnameinfo` hostlen is `size_t` on FreeBSD |
| `patch-crates_natives_src_lib.rs` | gate `pub mod desktop` off on FreeBSD (enigo/xcap and Linux-only crates do not build) |
| `patch-crates_natives_src_shell_vfs.rs` | map the `ENODATA` errno name to `ENOATTR` |
| `patch-crates_shell_src_sys_socket.rs` | `getnameinfo` hostlen is `size_t` on FreeBSD |
| `patch-crates_shell_src_sys_tty.rs` | define `IUTF8` (`0o040000`) for FreeBSD (libc crate lacks it) |
| `patch-crates_shell_src_vfs.rs` | use `ENOATTR` for a missing extended attribute |
| `patch-packages_natives_native_loader-state.js` | accept `freebsd-x64`/`freebsd-arm64` in `SUPPORTED_PLATFORMS` |
| `patch-packages_utils_src_postmortem.ts` | **bug fix:** skip the SIGUSR1 inspector handler on FreeBSD (see below) |

### The SIGUSR1 bug

omp registers `process.on("SIGUSR1")` in `packages/utils/src/postmortem.ts`
to open the inspector on demand. On FreeBSD JavaScriptCore keeps **SIGUSR1**
as its GC thread suspend/resume signal (`WTF/wtf/posix/ThreadingPOSIX.cpp`
defaults `sigThreadSuspendResume` to SIGUSR1 on non-Darwin; Bun only repoints
it to SIGPWR on Linux). Bun's `src/jsc/bindings/BunProcess.cpp` reserves
`sigThreadSuspendResume` only in its `#if OS(LINUX)` branch — the
`#elif OS(DARWIN) || OS(FREEBSD)` branch excludes only SIGKILL/SIGSTOP — so a
JS listener replaces JSC's handler, and every stop-the-world GC then waits
forever. The stray SIGUSR1 also fires the handler, which is why
`Inspector opened: undefined` shows up on stderr unexpectedly.

The same conflict makes `bun:jsc`'s `samplingProfilerStackTraces()` /
`profile()` hang once a SIGUSR1 listener exists (the loop watchdog's
`ui.loop-blocked` attribution is the first casualty). Skipping the handler on
FreeBSD fixes both; `SIGUSR2` (`omp debug`) is unaffected. This is really a
Bun bug — worth reporting upstream, and the same class of fix as the
`lang/bun` port's SIGUSR1 patch and opencode's `heap.ts` fix.

### Porting notes

- `kinfo_proc` sysctl MIBs: `[CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]` for
  one process, `[CTL_KERN, KERN_PROC, KERN_PROC_ALL]` (3 elements — a trailing
  0 returns `EINVAL`), `KERN_PROC_PID | KERN_PROC_INC_THREAD` per thread,
  `KERN_PROC_ARGS` for argv and `KERN_PROC_ENV` for the environment.
- `libc::kinfo_proc` holds raw kernel pointers; `ProcInfo` copies the scalar
  fields so snapshots stay `Send` (otherwise async ps/pgrep futures fail to
  compile).
- `libc::kevent` on FreeBSD needs `ext: [0; 4]`.
- `libc` lacks `ENODATA` and `IUTF8` on FreeBSD, and types `getnameinfo`'s
  host length as `size_t`.

## Layout

```
build.sh       orchestration (clone -> patch -> deps -> native -> CLI -> stage)
files/         patches, kept in FreeBSD port style
work/          source tree, cargo target, step stamps (gitignored)
distfiles/     bun install cache, shared across builds (gitignored)
stage/         output binary (gitignored)
oh-my-pi/      local upstream checkout used to maintain the patches (gitignored)
```

Useful environment overrides for `build.sh`: `WORK=`, `STAGE=`, `CACHE=`
(defaults: `./work`, `./stage`, `./distfiles/bun-cache`), `BUN=`,
`CARGO_MIRROR=`, `CMAKE_GENERATOR=`.

## Upgrading to a new oh-my-pi release

1. Bump `OMP_TAG` in `build.sh` (and the README pin).
2. `rm -rf work` and re-run. Upstream restructures the Rust crates often
   (`pi-shell` → `shell`, `pi-natives` → `natives` happened in v18/v19), so
   the `patch-crates_*` files may need rebasing or moving to the renamed
   paths; `patch -N -p0` reports rejects clearly.
3. Regenerate a drifted patch with
   `git -C work/oh-my-pi diff --no-prefix -- <path>` and rewrite its header to
   `--- <path>.orig` / `+++ <path>`, keeping the leading description.
4. Check `rust-toolchain.toml` (nightly pin) and `engines.bun` in
   `packages/coding-agent/package.json` (minimum Bun version).

## Known limitations

- Desktop automation (computer-use tool: mouse/keyboard/screen capture) is
  disabled — the `desktop` module needs enigo/xcap and Linux crates.
- `onnxruntime-node` is stubbed: local tiny-model features (session title
  generation, memory extraction, local embeddings) are disabled; cloud
  providers work normally.
- The SIGUSR1 inspector hotkey is unavailable on FreeBSD (see above).
- arm64 is untested; the port is arch-parametrised (`freebsd-arm64` is in the
  loader platform list).

## Feeding the FreeBSD port

The `patch-*` files are deliberately in the style used by FreeBSD ports
(`patch-<path with underscores>`, `patch -p0`). When a new oh-my-pi lands here,
the same files can be dropped into a port with minimal changes.
