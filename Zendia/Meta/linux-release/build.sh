#!/usr/bin/env bash
# Builds the Linux release on Ubuntu 22.04, the oldest Linux Zendia supports, in a container. The sources are mounted
# read-only and everything built goes to Build/linux-release, which takes the place of Build/ inside.
# Zendia's extension host is the cgx-webext checkout next to this repository, so that is mounted too.
#
#   build.sh [deps|engine|zendia|package|appimage|all]
#   build.sh instrumented      (an engine that records which code runs, for ../record_engine_profile.py)
#
# The engine is optimized at link time and with the newest profile in Build/linux-release/profiles, when there is one. That
# of ARM is not: it can't be tested here.
# ENGINE_BUILD is a folder to build the engine in instead of Build/linux-release/release, such as one on another disk.
#
# The tarball and the AppImage end up in Build/linux-release/dist. JOBS limits what runs at once (default 8).
# ARCH=aarch64 builds for 64-bit ARM on this same computer, in Build/linux-release-arm64 (see arm64/Dockerfile). It uses
# the vcpkg checkout of the x86-64 build, so run that one's `deps` first.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
STAGE="${1:-all}"
JOBS="${JOBS:-8}"
ARCH="${ARCH:-x86_64}"
case "$ARCH" in
  x86_64) SUFFIX="" ;;
  aarch64) SUFFIX="-arm64" ;;
  *) echo "unknown processor: $ARCH" >&2; exit 2 ;;
esac

if [ ! -f /.dockerenv ]; then
  case "$STAGE" in all | engine) python3 "$ROOT/Zendia/Meta/check_closure_captures.py" ;; esac
  OUT="$ROOT/Build/linux-release$SUFFIX"
  RUST="$(dirname "$(dirname "$(rustup which --toolchain 1.98.0 cargo)")")"
  CARGO="${CARGO_HOME:-$HOME/.cargo}"
  mkdir -p "$OUT/home" "$OUT/cargo-home" "$CARGO/registry" "$CARGO/git"
  # Downloads the engine's build has already made here.
  [ -d "$OUT/caches" ] || [ ! -d "$ROOT/Build/caches" ] || cp -r "$ROOT/Build/caches" "$OUT/caches"
  docker image inspect zendia-jammy >/dev/null 2>&1 || docker build -t zendia-jammy "$(dirname "$0")"
  VCPKG=()
  if [ "$ARCH" = aarch64 ]; then
    docker image inspect zendia-jammy-arm64 >/dev/null 2>&1 || docker build -t zendia-jammy-arm64 "$(dirname "$0")/arm64"
    [ -x "$ROOT/Build/linux-release/vcpkg-release/vcpkg" ] || { echo "run '$0 deps' for x86-64 first" >&2; exit 1; }
    mkdir -p "$OUT/vcpkg-release"
    VCPKG=(-v "$ROOT/Build/linux-release/vcpkg-release:/src/Build/vcpkg-release")
  fi
  IMAGE="zendia-jammy$SUFFIX"
  if [ "$STAGE" = instrumented ]; then
    ENGINE_BUILD="${ENGINE_BUILD:-$OUT/instrumented}"
    IMAGE=zendia-jammy-instrumented
    docker image inspect "$IMAGE" >/dev/null 2>&1 || docker build -t "$IMAGE" "$(dirname "$0")/instrumented"
  fi
  # Every build sees the same paths, by which a profile tells functions of the same name apart.
  ENGINE=()
  if [ -n "${ENGINE_BUILD:-}" ]; then
    [ -d "$OUT/release/vcpkg_installed" ] || { echo "run '$0 deps' first" >&2; exit 1; }
    mkdir -p "$ENGINE_BUILD/vcpkg_installed"
    ENGINE=(-v "$ENGINE_BUILD:/src/Build/release" -v "$OUT/release/vcpkg_installed:/src/Build/release/vcpkg_installed:ro")
  fi
  exec docker run --rm --init --name "zendia-linux-release$SUFFIX-$STAGE" --cpu-shares 512 --user "$(id -u):$(id -g)" \
    -v "$ROOT:/src:ro" -v "$OUT:/src/Build" ${VCPKG[@]+"${VCPKG[@]}"} ${ENGINE[@]+"${ENGINE[@]}"} -v "$ROOT/../cgx-webext:/cgx-webext:ro" \
    -v "$RUST:/rust:ro" -v "$CARGO/registry:/src/Build/cargo-home/registry" -v "$CARGO/git:/src/Build/cargo-home/git" \
    -e HOME=/src/Build/home -e CARGO_HOME=/src/Build/cargo-home -e CARGO_INCREMENTAL=0 -e JOBS="$JOBS" -e ARCH="$ARCH" -e VCPKG_FLAGS="${VCPKG_FLAGS:-}" -e NINJA_FLAGS="${NINJA_FLAGS:-}" \
    "$IMAGE" bash /src/Zendia/Meta/linux-release/build.sh "$STAGE"
fi

export PATH="/rust/bin:$PATH"
B=/src/Build/release
TRIPLET=x64-linux-dynamic
PROGRAMS=/src/Build/zendia-target/release
CROSS=() CARGO_CROSS=()
if [ "$ARCH" = aarch64 ]; then
  HERE=/src/Zendia/Meta/linux-release/arm64 TOOLS=/usr/local/arm64
  TRIPLET=arm64-linux-dynamic
  PROGRAMS=/src/Build/zendia-target/aarch64-unknown-linux-gnu/release
  CROSS=(-DVCPKG_CHAINLOAD_TOOLCHAIN_FILE="$HERE/toolchain.cmake" -DRUST_TARGET_TRIPLE=aarch64-unknown-linux-gnu)
  CARGO_CROSS=(--target aarch64-unknown-linux-gnu)
  export PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig PKG_CONFIG_ALLOW_CROSS=1
  export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$TOOLS/clang" CC_aarch64_unknown_linux_gnu="$TOOLS/clang" \
    CXX_aarch64_unknown_linux_gnu="$TOOLS/clang++" AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar
fi

# ladybird.py builds the libraries only for the computer it runs on.
deps_arm64() {
  export VCPKG_ROOT=/src/Build/vcpkg-release VCPKG_MAX_CONCURRENCY="$JOBS"
  export VCPKG_BINARY_SOURCES="clear;files,/src/Build/caches/vcpkg-binary-cache,readwrite"
  export X_VCPKG_ASSET_SOURCES="clear;x-azurl,https://vcpkg-assets.ladybird.org/source-assets/,,read"
  mkdir -p "$B" /src/Build/caches/vcpkg-binary-cache
  # Read for the programs that run during the build too, so it names this computer's compilers. CMake writes it again.
  printf 'set(ENV{CC} clang-22)\nset(ENV{CXX} clang++-22)\n' > "$B/build-vcpkg-variables.cmake"
  # libpsl builds a program for itself, and vcpkg names no compiler of this computer for that.
  local PORTS=/src/Build/ports
  rm -rf "$PORTS" && mkdir -p "$PORTS" && cp -r /src/Meta/CMake/vcpkg/overlay-ports/libpsl "$PORTS/"
  sed -i "s|^vcpkg_configure_meson(|set(VCPKG_MESON_NATIVE_FILE \"$HERE/meson-native.ini\")\n&|" "$PORTS/libpsl/portfile.cmake"
  grep -q VCPKG_MESON_NATIVE_FILE "$PORTS/libpsl/portfile.cmake"
  cd /src
  "$VCPKG_ROOT/vcpkg" install --triplet="$TRIPLET" --host-triplet=x64-linux-dynamic \
    --overlay-ports="$PORTS" --overlay-ports=/src/Meta/CMake/vcpkg/overlay-ports \
    --overlay-triplets="$HERE/triplets" --overlay-triplets=/src/Meta/CMake/vcpkg/release-triplets \
    --x-install-root="$B/vcpkg_installed" --x-buildtrees-root=/src/Build/vcpkg/buildtrees \
    --x-packages-root=/src/Build/vcpkg/packages --clean-after-build --no-print-usage --disable-metrics ${VCPKG_FLAGS:-}
}

deps() {
  if [ "$ARCH" = aarch64 ]; then deps_arm64; return; fi
  python3 /src/Meta/ladybird.py deps --preset Release --cc clang-22 --cxx clang++-22 -j "$JOBS"
}

engine() {
  cd /src
  local OPTIMIZE=() PROFILE
  if [ "${1:-}" = instrumented ]; then
    OPTIMIZE=(-DLADYBIRD_PGO_GENERATE=ON -DBUILD_SHARED_LIBS=OFF)
  elif [ "$ARCH" != aarch64 ]; then
    PROFILE="$(ls -t /src/Build/profiles/*.profdata 2>/dev/null | head -n 1 || true)"
    [ -n "$PROFILE" ] || echo "no profile in Build/linux-release/profiles: the engine will be slower" >&2
    OPTIMIZE=(-DLADYBIRD_ENABLE_LTO=ON -DLAGOM_LINK_POOL_SIZE=2 -DLADYBIRD_PGO_PROFILE="$PROFILE")
  fi
  LADYBIRD_SOURCE_DIR=/src VCPKG_ROOT=/src/Build/vcpkg-release cmake --preset Release -S /src -B "$B" \
    -DCMAKE_BUILD_TYPE=Release $([ "$ARCH" = aarch64 ] || echo "-DCMAKE_C_COMPILER=clang-22 -DCMAKE_CXX_COMPILER=clang++-22") \
    ${CROSS[@]+"${CROSS[@]}"} -DVCPKG_MANIFEST_INSTALL=OFF -DVCPKG_TARGET_TRIPLET="$TRIPLET" -DVCPKG_HOST_TRIPLET=x64-linux-dynamic \
    -DLADYBIRD_BASELINE_CPU_TARGET=ON -DLADYBIRD_ENABLE_UPDATE_CHECK=OFF -DLADYBIRD_ENABLE_CCACHE=OFF \
    -DLADYBIRD_BUILD_QT=OFF -DENABLE_GUI_TARGETS=ON -DZENDIA_WIDEVINE=ON -DBUILD_TESTING=OFF -DQt6_DIR=/src/Zendia/Meta/linux-release/qt6-stand-in \
    ${OPTIMIZE[@]+"${OPTIMIZE[@]}"}
  ninja -C "$B" -j "$JOBS" ${NINJA_FLAGS:-} AudioServer CameraServer CdmServer Compositor Hub ImageDecoder MediaServer RequestServer \
    SystemProbe VideoDecoderServer WebContent WebRTCClient UI/Qt/ladybird_build_resource_files
}

zendia() {
  cd /src/Zendia
  CARGO_TARGET_DIR=/src/Build/zendia-target cargo build --release -j "$JOBS" --workspace ${CARGO_CROSS[@]+"${CARGO_CROSS[@]}"} \
    $(python3 -c 'import sys; sys.path.insert(0, "Meta"); from packaging.linux import ZENDIA_BINARIES as b
print(" ".join(f"--bin {n}" for n in b))')
}

package() {
  cd /src
  [ "$ARCH" != aarch64 ] || export PATH="$TOOLS/bin:$PATH"
  python3 Zendia/Meta/zendia.py package tarball --engine-build-dir "$B" \
    --zendia-bin-dir "$PROGRAMS" --arch "$ARCH" --output /src/Build/dist
}

# Packed by the AppImage project's own tool, which is downloaded once. It runs unpacked, as a container has no FUSE.
appimage() {
  cd /src
  [ "$ARCH" != aarch64 ] || export PATH="$TOOLS/bin:$PATH"
  if [ ! -x /src/Build/tools/appimagetool ]; then
    mkdir -p /src/Build/tools
    curl -sSfL --retry 3 -o /src/Build/tools/appimagetool \
      https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage
    chmod +x /src/Build/tools/appimagetool
  fi
  PATH="/src/Build/tools:$PATH" python3 Zendia/Meta/zendia.py package appimage --engine-build-dir "$B" \
    --zendia-bin-dir "$PROGRAMS" --arch "$ARCH" --output /src/Build/dist
}

case "$STAGE" in
  all) deps; engine; zendia; package; appimage ;;
  instrumented) engine instrumented ;;
  deps|engine|zendia|package|appimage) "$STAGE" ;;
  *) echo "unknown stage: $STAGE" >&2; exit 2 ;;
esac
