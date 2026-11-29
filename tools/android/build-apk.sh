#!/usr/bin/env bash
set -euo pipefail

# Build a signed RusTudio Android APK (arm64-v8a, x86_64, or universal).
# Usage:
#   ./tools/android/build-apk.sh [--abi x86_64|arm64-v8a|universal] [--profile dev|agent|release] [--bundle-studio]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

ABI="x86_64"
PROFILE="agent"
API_LEVEL=29
BUNDLE_STUDIO=0
DEBUGGABLE=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --abi) ABI="$2"; shift 2 ;;
    --profile) PROFILE="$2"; shift 2 ;;
    --api) API_LEVEL="$2"; shift 2 ;;
    --bundle-studio) BUNDLE_STUDIO=1; shift ;;
    --no-studio-bundle) BUNDLE_STUDIO=0; shift ;;
    --debuggable) DEBUGGABLE=1; shift ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
NDK_DIR="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* 2>/dev/null | sort -V | tail -n 1)}"
BUILD_TOOLS="$(ls -d "$ANDROID_HOME"/build-tools/* 2>/dev/null | sort -V | tail -n 1)"
PLATFORM_JAR="$ANDROID_HOME/platforms/android-35/android.jar"

if [[ -z "${JAVA_HOME:-}" || ! -x "$JAVA_HOME/bin/javac" ]]; then
  export JAVA_HOME="$(dirname "$(dirname "$(readlink -f "$(command -v javac)")")")"
fi

TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64"
SYSROOT="$TOOLCHAIN/sysroot"
AAPT2="$BUILD_TOOLS/aapt2"
D8="$BUILD_TOOLS/d8"
ZIPALIGN="$BUILD_TOOLS/zipalign"
APKSIGNER="$BUILD_TOOLS/apksigner"

for tool in "$AAPT2" "$D8" "$ZIPALIGN" "$APKSIGNER" "$PLATFORM_JAR"; do
  if [[ ! -e "$tool" ]]; then
    echo "Missing required Android SDK file: $tool" >&2
    exit 1
  fi
done

case "$ABI" in
  arm64-v8a) ABIS=(arm64-v8a) ;;
  x86_64)    ABIS=(x86_64) ;;
  universal) ABIS=(arm64-v8a x86_64) ;;
  *) echo "Unsupported --abi '$ABI' (use arm64-v8a, x86_64, or universal)" >&2; exit 2 ;;
esac

case "$PROFILE" in
  dev)     CARGO_PROFILE_ARGS=(); PROFILE_DIR="debug" ;;
  agent)   CARGO_PROFILE_ARGS=(--profile agent); PROFILE_DIR="agent" ;;
  release) CARGO_PROFILE_ARGS=(--release); PROFILE_DIR="release" ;;
  *) echo "Unsupported --profile '$PROFILE' (use dev, agent, or release)" >&2; exit 2 ;;
esac

STAGE="$REPO_ROOT/target/android-apk-$ABI-$PROFILE"
BUNDLE_CACHE="$REPO_ROOT/target/android-studio-bundle.tar.zst"
OUT_DIR="$REPO_ROOT/dist"
mkdir -p "$STAGE" "$OUT_DIR"

echo "==> [1/6] Generating launcher icon & compiling Android resources"
RES_DIR="$STAGE/res"
rm -rf "$RES_DIR"
mkdir -p "$RES_DIR/mipmap-mdpi" "$RES_DIR/mipmap-hdpi" "$RES_DIR/mipmap-xhdpi" \
         "$RES_DIR/mipmap-xxhdpi" "$RES_DIR/mipmap-xxxhdpi" \
         "$RES_DIR/mipmap-anydpi-v26" "$RES_DIR/values"

cat > "$RES_DIR/values/colors.xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#191A1F</color>
</resources>
XML

cat > "$RES_DIR/mipmap-anydpi-v26/ic_launcher.xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
XML

python3 - "$REPO_ROOT/assets" "$RES_DIR" <<'PY'
import os, sys, shutil
assets_dir, res_dir = sys.argv[1], sys.argv[2]
candidates = [
    os.path.join(assets_dir, "icons", "rustudio-512.png"),
    os.path.join(assets_dir, "icons", "rustudio-1024.png"),
    os.path.join(assets_dir, "icons", "rustudio-256.png"),
    os.path.join(assets_dir, "icon-256.png"),
    os.path.join(assets_dir, "logo.png"),
]
src = next((p for p in candidates if os.path.isfile(p)), None)
if not src:
    raise SystemExit("RusTudio launcher icon not found under assets/icons/")

try:
    from PIL import Image
    im = Image.open(src).convert("RGBA")
    # Adaptive icon foreground (432x432 xxxhdpi): place logo inside Android's
    # 66/108dp safe zone (~64% of canvas) so circular/squircle masks never clip Ferris.
    fg_size = 432
    fg = Image.new("RGBA", (fg_size, fg_size), (0, 0, 0, 0))
    logo_sz = int(round(fg_size * 0.68))
    resized = im.resize((logo_sz, logo_sz), Image.Resampling.LANCZOS)
    off = (fg_size - logo_sz) // 2
    fg.alpha_composite(resized, (off, off))
    fg.save(os.path.join(res_dir, "mipmap-xxxhdpi", "ic_launcher_foreground.png"))

    # Legacy multi-density launcher icons with dark Studio backdrop.
    bg_col = (25, 26, 31, 255)
    for folder, px in (
        ("mipmap-mdpi", 48),
        ("mipmap-hdpi", 72),
        ("mipmap-xhdpi", 96),
        ("mipmap-xxhdpi", 144),
        ("mipmap-xxxhdpi", 192),
    ):
        canvas = Image.new("RGBA", (px, px), bg_col)
        inner = max(1, int(round(px * 0.84)))
        part = im.resize((inner, inner), Image.Resampling.LANCZOS)
        o = (px - inner) // 2
        canvas.alpha_composite(part, (o, o))
        canvas.save(os.path.join(res_dir, folder, "ic_launcher.png"))
except ImportError:
    shutil.copyfile(src, os.path.join(res_dir, "mipmap-xxxhdpi", "ic_launcher_foreground.png"))
    shutil.copyfile(src, os.path.join(res_dir, "mipmap-xhdpi", "ic_launcher.png"))
PY

"$AAPT2" compile --dir "$RES_DIR" -o "$STAGE/res.zip"

echo "==> [2/6] Compiling RustudioActivity.java -> classes.dex"
JAVA_OUT="$STAGE/java-classes"
rm -rf "$JAVA_OUT" && mkdir -p "$JAVA_OUT"
javac \
  --release 11 \
  -cp "$PLATFORM_JAR" \
  -d "$JAVA_OUT" \
  "$REPO_ROOT/crates/rustudio-android/android/src/com/rustudio/app/RustudioActivity.java"
"$D8" \
  --lib "$PLATFORM_JAR" \
  --min-api "$API_LEVEL" \
  --output "$STAGE" \
  "$JAVA_OUT/com/rustudio/app/"*.class

echo "==> [3/6] Packaging Roblox Studio installed content bundle"
if [[ "$BUNDLE_STUDIO" -eq 1 && ! -f "$BUNDLE_CACHE" ]]; then
  VINEGAR_ROOT="$(ls -dt "$HOME/.var/app/org.vinegarhq.Vinegar/data/vinegar/versions"/version-* 2>/dev/null | head -n 1 || true)"
  RUSTUDIO_STUDIO="$HOME/.local/share/rustudio/studio"
  SRC_STUDIO=""
  if [[ -n "$VINEGAR_ROOT" && -d "$VINEGAR_ROOT/ExtraContent/scripts/PlayerScripts" ]]; then
    SRC_STUDIO="$VINEGAR_ROOT"
  elif [[ -d "$RUSTUDIO_STUDIO/ExtraContent/scripts/PlayerScripts" ]]; then
    SRC_STUDIO="$RUSTUDIO_STUDIO"
  fi

  if [[ -n "$SRC_STUDIO" ]]; then
    echo "    -> Packing Studio content from: $SRC_STUDIO"
    BUNDLE_TMP="$STAGE/studio-bundle-tree"
    rm -rf "$BUNDLE_TMP"
    mkdir -p "$BUNDLE_TMP/studio"

    for sub in \
      "content/avatar" \
      "content/configs" \
      "content/fonts" \
      "content/models" \
      "content/sky" \
      "content/sounds" \
      "content/textures" \
      "content/studio_svg_textures" \
      "ExtraContent/models" \
      "ExtraContent/scripts" \
      "ExtraContent/textures" \
      "PlatformContent/pc/fonts" \
      "PlatformContent/pc/terrain" \
      "PlatformContent/pc/textures" \
      "StudioContent/models" \
      "StudioContent/textures"; do
      if [[ -d "$SRC_STUDIO/$sub" ]]; then
        mkdir -p "$BUNDLE_TMP/studio/$(dirname "$sub")"
        cp -a "$SRC_STUDIO/$sub" "$BUNDLE_TMP/studio/$sub"
      elif [[ -d "$RUSTUDIO_STUDIO/$sub" ]]; then
        mkdir -p "$BUNDLE_TMP/studio/$(dirname "$sub")"
        cp -a "$RUSTUDIO_STUDIO/$sub" "$BUNDLE_TMP/studio/$sub"
      fi
    done

    # Copy LuaPackages UI assets (BuilderIcons, FoundationImages sprites, fonts — skip .lua sources)
    if [[ -d "$SRC_STUDIO/ExtraContent/LuaPackages" ]]; then
      python3 - "$SRC_STUDIO/ExtraContent/LuaPackages" "$BUNDLE_TMP/studio/ExtraContent/LuaPackages" <<'PY'
import os, shutil, sys
src_root, dst_root = sys.argv[1], sys.argv[2]
exts = (".png", ".ttf", ".otf", ".dds", ".webp")
count = 0
for dirpath, _, filenames in os.walk(src_root):
    for fn in filenames:
        low = fn.lower()
        if low.endswith(exts) or low == "buildericons.json":
            rel = os.path.relpath(os.path.join(dirpath, fn), src_root)
            dst = os.path.join(dst_root, rel)
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            shutil.copy2(os.path.join(dirpath, fn), dst)
            count += 1
print(f"    -> Copied {count} LuaPackages image/font/icon assets")
PY
    fi

    if [[ -f "$SRC_STUDIO/ReflectionMetadata.xml" ]]; then
      cp -a "$SRC_STUDIO/ReflectionMetadata.xml" "$BUNDLE_TMP/studio/ReflectionMetadata.xml"
    elif [[ -f "$RUSTUDIO_STUDIO/ReflectionMetadata.xml" ]]; then
      cp -a "$RUSTUDIO_STUDIO/ReflectionMetadata.xml" "$BUNDLE_TMP/studio/ReflectionMetadata.xml"
    fi

    if [[ -f "$RUSTUDIO_STUDIO/.rustudio-studio-version" ]]; then
      cp -a "$RUSTUDIO_STUDIO/.rustudio-studio-version" "$BUNDLE_TMP/studio/.rustudio-studio-version"
    else
      VER="$(basename "$SRC_STUDIO")"
      echo "$VER legacy-textures-1" > "$BUNDLE_TMP/studio/.rustudio-studio-version"
    fi

    if [[ -d "$HOME/.local/share/rustudio/classic-sounds" ]]; then
      cp -a "$HOME/.local/share/rustudio/classic-sounds" "$BUNDLE_TMP/classic-sounds"
    fi

    tar --format=pax -C "$BUNDLE_TMP" -cf - . | zstd -T0 -6 -o "$BUNDLE_CACHE.tmp"
    mv "$BUNDLE_CACHE.tmp" "$BUNDLE_CACHE"
    rm -rf "$BUNDLE_TMP"
    ls -lh "$BUNDLE_CACHE"
  else
    echo "    -> No local Roblox Studio content found; APK will download on first launch"
  fi
elif [[ "$BUNDLE_STUDIO" -eq 1 && -f "$BUNDLE_CACHE" ]]; then
  echo "    -> Reusing cached Studio content bundle: $(ls -lh "$BUNDLE_CACHE" | awk '{print $5, $9}')"
fi

echo "==> [4/6] Building Rust native library (${ABIS[*]}, profile=$PROFILE)"
mkdir -p "$STAGE/apk-staging/lib" "$STAGE/apk-staging/assets"
cp "$REPO_ROOT/api-dump.json" "$STAGE/apk-staging/assets/api-dump.json"

for abi in "${ABIS[@]}"; do
  case "$abi" in
    arm64-v8a)
      TARGET="aarch64-linux-android"
      TRIPLE="aarch64-linux-android"
      ENV_TARGET="AARCH64_LINUX_ANDROID"
      CLANG_ARCH="aarch64"
      ;;
    x86_64)
      TARGET="x86_64-linux-android"
      TRIPLE="x86_64-linux-android"
      ENV_TARGET="X86_64_LINUX_ANDROID"
      CLANG_ARCH="x86_64"
      ;;
  esac

  CC_BIN="$TOOLCHAIN/bin/${TRIPLE}${API_LEVEL}-clang"
  CXX_BIN="$TOOLCHAIN/bin/${TRIPLE}${API_LEVEL}-clang++"
  AR_BIN="$TOOLCHAIN/bin/llvm-ar"
  RANLIB_BIN="$TOOLCHAIN/bin/llvm-ranlib"
  BUILTINS_LIB="$(find "$TOOLCHAIN/lib/clang" -name "libclang_rt.builtins-${CLANG_ARCH}-android.a" 2>/dev/null | head -n 1 || true)"

  echo "    -> cargo build --target $TARGET ${CARGO_PROFILE_ARGS[*]}"
  (
    cd "$REPO_ROOT"
    export "CARGO_TARGET_${ENV_TARGET}_LINKER=$CC_BIN"
    export "CC_${TARGET//-/_}=$CC_BIN"
    export "CXX_${TARGET//-/_}=$CXX_BIN"
    export "AR_${TARGET//-/_}=$AR_BIN"
    export "RANLIB_${TARGET//-/_}=$RANLIB_BIN"
    RUSTFLAGS_EXTRA="-C link-arg=-Wl,-z,max-page-size=16384"
    if [[ -n "$BUILTINS_LIB" ]]; then
      # Statically link compiler-rt builtins (e.g. __clear_cache on aarch64)
      # so Android's dynamic linker never fails with UnsatisfiedLinkError.
      RUSTFLAGS_EXTRA="$RUSTFLAGS_EXTRA -C link-arg=$BUILTINS_LIB"
    fi
    export "CARGO_TARGET_${ENV_TARGET}_RUSTFLAGS=$RUSTFLAGS_EXTRA"
    cargo build \
      -p rustudio-android \
      --target "$TARGET" \
      "${CARGO_PROFILE_ARGS[@]}"
  )

  SO_OUT="$STAGE/apk-staging/lib/$abi/librustudio_android.so"
  mkdir -p "$STAGE/apk-staging/lib/$abi"
  cp "$REPO_ROOT/target/$TARGET/$PROFILE_DIR/librustudio_android.so" "$SO_OUT"
  if [[ "$PROFILE" == "release" ]]; then
    "$TOOLCHAIN/bin/llvm-strip" --strip-unneeded "$SO_OUT"
  else
    "$TOOLCHAIN/bin/llvm-strip" --strip-debug "$SO_OUT"
  fi
  if "$TOOLCHAIN/bin/llvm-nm" -D -u "$SO_OUT" | grep -qE '[[:space:]]__clear_cache(@|$)'; then
    echo "ERROR: $SO_OUT still has unresolved __clear_cache symbol!" >&2
    exit 1
  fi
  cp "$SYSROOT/usr/lib/$TRIPLE/libc++_shared.so" "$STAGE/apk-staging/lib/$abi/libc++_shared.so"
done

echo "==> [5/6] Linking, packaging & aligning APK"
UNALIGNED="$STAGE/rustudio-unaligned.apk"
ALIGNED="$STAGE/rustudio-aligned.apk"
FINAL_APK="$OUT_DIR/rustudio-android-${ABI}.apk"
rm -f "$UNALIGNED" "$ALIGNED" "$FINAL_APK"

MANIFEST_IN="$REPO_ROOT/crates/rustudio-android/android/AndroidManifest.xml"
MANIFEST_STAGE="$STAGE/AndroidManifest.xml"
cp "$MANIFEST_IN" "$MANIFEST_STAGE"
if [[ "$DEBUGGABLE" -eq 1 ]]; then
  sed -i 's/android:allowBackup="true"/android:allowBackup="true"\n        android:debuggable="true"/' "$MANIFEST_STAGE"
fi

"$AAPT2" link \
  -I "$PLATFORM_JAR" \
  --manifest "$MANIFEST_STAGE" \
  --auto-add-overlay \
  -R "$STAGE/res.zip" \
  -A "$STAGE/apk-staging/assets" \
  -o "$UNALIGNED"

cp "$STAGE/classes.dex" "$STAGE/apk-staging/classes.dex"
(
  cd "$STAGE/apk-staging"
  python3 - "$UNALIGNED" "$BUNDLE_STUDIO" "$BUNDLE_CACHE" <<'PY'
import os, sys, zipfile
apk, bundle_flag, bundle_path = sys.argv[1], int(sys.argv[2]), sys.argv[3]
with zipfile.ZipFile(apk, "a") as zf:
    zf.write("classes.dex", "classes.dex", compress_type=zipfile.ZIP_DEFLATED)
    if bundle_flag and os.path.isfile(bundle_path):
        # Already zstd-compressed; store uncompressed so Android doesn't double-inflate it.
        zf.write(bundle_path, "assets/studio-bundle.tar.zst", compress_type=zipfile.ZIP_STORED)
    for root, _, files in os.walk("lib"):
        for f in sorted(files):
            full = os.path.join(root, f)
            arc = full.replace("\\", "/")
            zf.write(full, arc, compress_type=zipfile.ZIP_STORED)
PY
)

"$ZIPALIGN" -f -P 16 4 "$UNALIGNED" "$ALIGNED"

echo "==> [6/6] Signing APK"
if [[ -n "${RUSTUDIO_KEYSTORE:-}" ]]; then
  KEYSTORE="$RUSTUDIO_KEYSTORE"
  if [[ ! -f "$KEYSTORE" ]]; then
    echo "Release keystore not found: $KEYSTORE" >&2
    exit 1
  fi
  KEY_ALIAS="${RUSTUDIO_KEY_ALIAS:-rustudio}"
  KS_PASS="${RUSTUDIO_KEYSTORE_PASS:-}"
  KEY_PASS="${RUSTUDIO_KEY_PASS:-$KS_PASS}"
  if [[ -z "$KS_PASS" ]]; then
    echo "RUSTUDIO_KEYSTORE is set, so RUSTUDIO_KEYSTORE_PASS must also be set" >&2
    exit 1
  fi
  echo "    -> Signing with release keystore: $KEYSTORE (alias: $KEY_ALIAS)"
else
  KEYSTORE="$HOME/.android/debug.keystore"
  KEY_ALIAS="androiddebugkey"
  KS_PASS="android"
  KEY_PASS="android"
  if [[ ! -f "$KEYSTORE" ]]; then
    mkdir -p "$(dirname "$KEYSTORE")"
    keytool -genkeypair -v \
      -keystore "$KEYSTORE" \
      -storepass android \
      -alias androiddebugkey \
      -keypass android \
      -keyalg RSA -keysize 2048 -validity 10000 \
      -dname "CN=Android Debug,O=Android,C=US"
  fi
  echo "    -> Signing with debug keystore: $KEYSTORE (set RUSTUDIO_KEYSTORE for release signing)"
fi

"$APKSIGNER" sign \
  --ks "$KEYSTORE" \
  --ks-pass "pass:$KS_PASS" \
  --ks-key-alias "$KEY_ALIAS" \
  --key-pass "pass:$KEY_PASS" \
  --out "$FINAL_APK" \
  "$ALIGNED"

"$APKSIGNER" verify --verbose "$FINAL_APK" | head -n 6
ls -lh "$FINAL_APK"
echo "DONE: $FINAL_APK"
