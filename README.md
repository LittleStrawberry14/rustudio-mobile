<p align="center">
  <img src="assets/icons/rustudio-256.png" width="128" alt="rustudio icon">
</p>

<h1 align="center">rustudio mobile</h1>

<p align="center">
  <a href="https://discord.gg/pdVZpADpWr"><img src="https://img.shields.io/badge/Discord-join%20the%20server-5865F2?logo=discord&logoColor=white" alt="Join the rustudio Discord"></a>
  <a href="https://github.com/rustudio-org/rustudio-mobile/releases"><img src="https://img.shields.io/github/v/release/rustudio-org/rustudio-mobile?label=release&color=2563eb" alt="Latest Release"></a>
</p>

**A native mobile Roblox Studio, written in Rust.** Open, edit, and save Roblox
places on Android, press Play, and run them with real Luau, physics,
characters, and GUIs—built on the same Rust engine as
[rustudio](https://github.com/rustudio-org/rustudio).

![Editing a place in rustudio mobile](docs/images/editor.png)

![Playing a place in rustudio mobile](docs/images/play-mode.png)

![Mobile menu in rustudio mobile](docs/images/menu.png)

![The rustudio mobile home screen](docs/images/home.png)

> This mobile port is still early (`v0.0.1`), so bug reports and contributions are super welcome! Come hang out, ask for help, or report issues on the [Discord](https://discord.gg/pdVZpADpWr).

## Features

- **Touch-first Mobile Editor:** Floating transform toolbar (Select, Move, Scale, Rotate, Transform, Box Select, Snap, World/Local space), multi-touch orbit/pan/pinch camera, on-screen fly thumbstick and altitude rocker, contextual selection action bar, and animated slide-out drawers for Explorer, Properties, Output, Toolbox, Terrain, Script Editor, and Plugins.
- **Customizable HUD & Display Controls:** 3-tab mobile menu (`Place`, `Controls`, `Display`) with layout presets, interactive HUD customization, shareable layout codes, orientation lock (`Auto` / `Landscape` / `Portrait`), `UI Scale`, and persisted `3D Resolution` scaling (`25%`–`100%`) so you can trade 3D render resolution for higher frame rates while keeping text and UI crisp.
- **Desktop UI Mode:** Switch to the full docked desktop Studio layout on tablets or external displays straight from the Display menu.
- **Play / Run on Device:** Real Luau VM, separate server and client, Studio-tuned physics solver, R15/R6 characters, virtual touch thumbstick + jump controls, sounds, tweens, and 2D/3D GUIs.
- **Files & Roblox Account:** Open and save `.rbxl` / `.rbxlx` places and `.rbxm` / `.rbxmx` models via Android's system file picker, sign in with your Roblox account to open and save your cloud experiences, load assets and avatars, and join Team Create.
- **Native Vulkan Rendering:** Hardware-accelerated `wgpu` rendering on Android 9+ (API 28+) with safe-area cutout handling and `mimalloc` for large places.

## Install (Android)

Download an APK from the [releases page](https://github.com/rustudio-org/rustudio-mobile/releases):

| APK | Target | Notes |
|---|---|---|
| `rustudio-android-arm64-v8a.apk` | **Most Android phones & tablets** | Recommended (`arm64-v8a`, smallest download) |
| `rustudio-android-x86_64.apk` | Android emulators & x86_64 devices | For desktop Android emulators / Chromebooks |
| `rustudio-android-universal.apk` | Both `arm64-v8a` and `x86_64` | Works everywhere |

Requires **Android 9.0 (API 28) or newer** with Vulkan or OpenGL ES 3.0. Verify downloads against `SHA256SUMS` on the release page.

### Studio content

On first launch, rustudio downloads Roblox Studio's built-in content (default
characters, player scripts, fonts, textures, sounds; about 60 MB) from Roblox's
CDN into app storage. The APKs do not redistribute Roblox Studio files.

## Build from source

Requirements:
- Rust 1.95+ with Android targets (`rustup target add aarch64-linux-android x86_64-linux-android`)
- Android SDK (API 35 platform + build-tools), Android NDK, and JDK 11+
- `rsvg-convert` and Python 3 (with Pillow) for generating the adaptive launcher icon

```sh
git clone https://github.com/rustudio-org/rustudio-mobile
cd rustudio-mobile

# Build a release APK for ARM64 phones
./tools/android/build-apk.sh --abi arm64-v8a --profile release

# Or x86_64 emulators / universal
./tools/android/build-apk.sh --abi x86_64 --profile release
./tools/android/build-apk.sh --abi universal --profile release
```

Signed APKs are written to `dist/`. To sign with your own keystore instead of
the default Android debug keystore, set `RUSTUDIO_KEYSTORE` (along with
`RUSTUDIO_KEY_ALIAS` and `RUSTUDIO_KEYSTORE_PASS`).

## Platforms

| Platform | Status |
|---|---|
| Android (`arm64-v8a`, API 28+) | Supported (early `v0.0.1`) |
| Android (`x86_64`, emulators) | Supported |
| iOS / iPadOS | Planned |

For Linux, Windows, and macOS desktop builds, see [rustudio](https://github.com/rustudio-org/rustudio).

## Signing in

Everything above works signed out using local files and built-in templates. To
open your own Roblox experiences or private assets, tap **Sign in** in the top
right and sign in via your browser or paste a `.ROBLOSECURITY` cookie. See
[docs/AUTH.md](docs/AUTH.md).

## Not affiliated with Roblox

rustudio is an independent project. It is not made, endorsed or supported by
Roblox Corporation. "Roblox" and "Roblox Studio" are trademarks of Roblox
Corporation.

This repository doesn't redistribute Roblox Studio or its content. Studio's
built-in content is downloaded from Roblox's own CDN onto your device on first
launch.

## License

MIT OR Apache-2.0, at your option. Vendored crates in `vendor/` keep their own
licences.
