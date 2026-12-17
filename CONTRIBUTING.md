# Contributing to Tarn

Issues and pull requests are welcome. For a change to the player or the backend, run the app and try it for real before opening a pull request.

Every push to `main` publishes a new release, and installed copies of Tarn offer it as an update. Work on a branch and open a pull request. [docs/RELEASING.md](docs/RELEASING.md) explains how releases work.

## What you need

On every system:

- [Rust](https://rustup.rs) 1.95 or newer
- Node.js 22 (22.12 or newer) or 24. CI uses 22
- [pnpm](https://pnpm.io) 12
- CMake and a C++ compiler, for the Whisper lyrics code

| System | Also install |
| --- | --- |
| Windows | Visual Studio Build Tools with "Desktop development with C++". On ARM64 also LLVM, with `LIBCLANG_PATH` set to its `bin` folder |
| macOS | Xcode. The Command Line Tools alone don't include the Metal compiler that GPUI needs |
| Linux | The packages listed in the [README](README.md#build-from-source) |

## Desktop app

```sh
pnpm install
pnpm run build
cd src-tauri
cargo run --features native --bin tarn-gpui
```

Add `--release` to judge speed or smoothness. `pnpm run build` makes the web UI that the sign-in window embeds, so you only repeat it after changing `src/`.

A development build uses the same data folder as an installed Tarn, and only one copy runs at a time. Quit the installed one first. The `playcheck`, `probe` and `soak` tools use that folder too, and `playcheck --batch` clears the audio cache.

### Installers

This edits `Cargo.toml` and `tauri.conf.json` and moves source files, so do it in a separate checkout:

```sh
node .github/use-gpui-desktop.mjs
pnpm run tauri build --features native --bundles nsis,msi --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

That is the Windows version, for Git Bash. On Linux use `--bundles deb,rpm,appimage` and install `patchelf` and `rpm`. On macOS use `--bundles app`. The `--config` part turns off update signing, which needs a private key. The packages land in `src-tauri/target/release/bundle/`.

## Android and iOS

Both are the Tauri app with the Svelte UI in `src/`. Run `pnpm install` first.

Android needs JDK 17, the Android SDK and NDK, and `rustup target add aarch64-linux-android`. Set `NDK_HOME` and `BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android` the way the "Init and build APK" step in [mobile.yml](.github/workflows/mobile.yml) does, then:

```sh
pnpm exec tauri android build --apk --debug --target aarch64
```

iOS needs a Mac with Xcode and `rustup target add aarch64-apple-ios`:

```sh
pnpm exec tauri ios init
pnpm exec tauri ios build --debug
```

Without an Apple signing certificate the export at the end fails. mobile.yml shows how CI builds an unsigned IPA. You can also run the Mobile workflow by hand on your fork and download the APK and IPA from the run.

## Servers

**Tarn Server** (Tarn in the browser) is built from `src-tauri/` and needs the same packages as the desktop app:

```sh
pnpm install
pnpm run build
pnpm run build:web
cd src-tauri
cargo run --features server --bin tarn-server
```

It prints its address and password. After adding or changing a Tauri command, run `python3 scripts/gen-server-dispatch.py` and commit the result. More in [SERVER.md](SERVER.md).

**The Listen Along relay** is a separate crate that needs only Rust:

```sh
cd server
cargo run
```

It listens on port 47821. More in [server/README.md](server/README.md).

## Checks

CI runs these on every pull request. From the repository root:

```sh
node --test .github/tests/*.test.mjs
pnpm install --frozen-lockfile
pnpm run build
```

From `src-tauri/`:

```sh
cargo check --all-targets
cargo clippy --all-targets -- -W clippy::correctness
cargo test --lib --bin playcheck
cargo build --features native --bin tarn-gpui
```

CI does the last one on Linux, Windows and macOS with `RUSTFLAGS="-D warnings"`, so a compiler warning fails it.

Tarn Server is checked only after a push to `main`. If you touched it, run `cargo test --lib --features server` in `src-tauri/` yourself.
