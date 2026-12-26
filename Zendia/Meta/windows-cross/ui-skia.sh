#!/usr/bin/env bash
# Zendia's window draws with a Skia that its author publishes ready-made, but not for Windows on ARM with OpenGL and
# Vulkan. This prepares the sources of that same version, so that cargo builds it along with the rest:
#
#     ARCH=aarch64 Zendia/Meta/windows-cross/ui-skia.sh
#     . Build/win-cross-arm64/env.sh && . Build/win-cross-arm64/ui-env.sh
#
# The libraries for x86_64 (deps.sh) come first: they bring `gn`, which Skia's build needs.
set -euo pipefail
. "$(dirname "$0")/arch.sh"; . "$WC/env.sh"
VERSION="$(sed -n '/^name = "freya-skia-bindings"$/{n;s/^version = "\(.*\)"$/\1/p}' "$ROOT/Zendia/Cargo.lock")"
CRATE="$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"freya-skia-bindings-$VERSION" | head -1)"
SOURCE="$WC/ui-skia/$VERSION"
GN="$SHARED/vcpkg_installed/x64-linux-dynamic/tools/gn/gn"
[ -x "$GN" ] || { echo "$GN is missing: run deps.sh for x86_64 first" >&2; exit 1; }

if [ ! -e "$SOURCE/ready" ]; then
  rm -rf "$SOURCE"; mkdir -p "$SOURCE"
  # Links to cargo's copy, which stays as it is. The libraries that Skia builds along are fetched at the revisions that
  # it names, without their tests and other data that the build never reads.
  cp -as "$CRATE/skia" "$SOURCE/skia"
  externals="$SOURCE/skia/third_party/externals"
  rm -rf "$externals"; mkdir "$externals"
  fetch() {
    local pin; pin="$(sed -n "s|^ *\"third_party/externals/$1\" *: *\"\(.*\)\",\$|\1|p" "$CRATE/skia/DEPS")"
    git init -q "$externals/$1"
    git -C "$externals/$1" fetch -q --depth 1 "${pin%@*}" "${pin#*@}"
    git -C "$externals/$1" checkout -q FETCH_HEAD
    rm -rf "$externals/$1/.git"
  }
  fetching=()
  for name in brotli expat freetype harfbuzz icu libjpeg-turbo libpng libwebp vulkanmemoryallocator wuffs zlib; do
    fetch "$name" & fetching+=($!)
  done
  for one in "${fetching[@]}"; do wait "$one"; done
  rm -rf "$externals"/{brotli/tests,expat/testdata,harfbuzz/perf,harfbuzz/test} \
    "$externals"/icu/{android,cast,chromecast_video,chromeos,ios} "$externals"/icu/source/{data,samples,test}
  touch "$SOURCE/ready"
fi

# The build looks for these under their Windows names.
ln -sf clang-cl "$WC/skia-clang/bin/clang-cl.exe"; ln -sf lld-link "$WC/skia-clang/bin/lld-link.exe"
ln -sf /usr/bin/llvm-lib "$WC/skia-clang/bin/llvm-lib"
# On Linux the package names neither Visual Studio nor clang, nor the flags that go with them. These match what the ready-made ones are built with.
cat > "$WC/ui-env.sh" <<EOF
export SKIA_SOURCE_DIR="$SOURCE/skia" SKIA_GN_COMMAND="$GN" SKIA_NINJA_COMMAND=/usr/bin/ninja LLVM_HOME="$WC/skia-clang"
export SKIA_GN_ARGS='target_os="win" win_sdk="$WC/sysroot/WindowsKits/10" win_sdk_version="$SDK" win_toolchain_version="$MSVC" win_vc="$WC/sysroot/VC" clang_win="$WC/skia-clang" clang_win_version="$(/usr/bin/clang -dumpversion | cut -d. -f1)" is_trivial_abi=false extra_cflags+=["/MD","-D__RTMINTRIN_H"]'
export BINDGEN_EXTRA_CLANG_ARGS_$TARGET_ENV="-Xmicrosoft-windows-sys-root $WC/sysroot"
EOF
echo "ready: $SOURCE"
