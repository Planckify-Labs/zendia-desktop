#!/usr/bin/env bash
# Builds the Linux release on Ubuntu 22.04, the oldest Linux Zendia supports, in a container. The sources are mounted
# read-only and everything built goes to Build/linux-release, which takes the place of Build/ inside.
# Zendia's extension host is the cgx-webext checkout next to this repository, so that is mounted too.
#
#   build.sh [deps|engine|zendia|package|appimage|all]
#
# The tarball and the AppImage end up in Build/linux-release/dist. JOBS limits what runs at once (default 8).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
STAGE="${1:-all}"
JOBS="${JOBS:-8}"

if [ ! -f /.dockerenv ]; then
  case "$STAGE" in all | engine) python3 "$ROOT/Zendia/Meta/check_closure_captures.py" ;; esac
  OUT="$ROOT/Build/linux-release"
  RUST="$(dirname "$(dirname "$(rustup which --toolchain 1.98.0 cargo)")")"
  CARGO="${CARGO_HOME:-$HOME/.cargo}"
  mkdir -p "$OUT/home" "$OUT/cargo-home" "$CARGO/registry" "$CARGO/git"
  # Downloads the engine's build has already made here.
  [ -d "$OUT/caches" ] || [ ! -d "$ROOT/Build/caches" ] || cp -r "$ROOT/Build/caches" "$OUT/caches"
  docker image inspect zendia-jammy >/dev/null 2>&1 || docker build -t zendia-jammy "$(dirname "$0")"
  exec docker run --rm --init --name "zendia-linux-release-$STAGE" --cpu-shares 512 --user "$(id -u):$(id -g)" \
    -v "$ROOT:/src:ro" -v "$OUT:/src/Build" -v "$ROOT/../cgx-webext:/cgx-webext:ro" \
    -v "$RUST:/rust:ro" -v "$CARGO/registry:/src/Build/cargo-home/registry" -v "$CARGO/git:/src/Build/cargo-home/git" \
    -e HOME=/src/Build/home -e CARGO_HOME=/src/Build/cargo-home -e CARGO_INCREMENTAL=0 -e JOBS="$JOBS" -e NINJA_FLAGS="${NINJA_FLAGS:-}" \
    zendia-jammy bash /src/Zendia/Meta/linux-release/build.sh "$STAGE"
fi

export PATH="/rust/bin:$PATH"
B=/src/Build/release

deps() {
  python3 /src/Meta/ladybird.py deps --preset Release --cc clang-22 --cxx clang++-22 -j "$JOBS"
}

engine() {
  cd /src
  LADYBIRD_SOURCE_DIR=/src VCPKG_ROOT=/src/Build/vcpkg-release cmake --preset Release -S /src -B "$B" \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang-22 -DCMAKE_CXX_COMPILER=clang++-22 \
    -DVCPKG_MANIFEST_INSTALL=OFF -DVCPKG_TARGET_TRIPLET=x64-linux-dynamic -DVCPKG_HOST_TRIPLET=x64-linux-dynamic \
    -DLADYBIRD_BASELINE_CPU_TARGET=ON -DLADYBIRD_ENABLE_UPDATE_CHECK=OFF -DLADYBIRD_ENABLE_CCACHE=OFF \
    -DLADYBIRD_BUILD_QT=OFF -DENABLE_GUI_TARGETS=ON -DZENDIA_WIDEVINE=ON -DBUILD_TESTING=OFF -DQt6_DIR=/src/Zendia/Meta/linux-release/qt6-stand-in
  ninja -C "$B" -j "$JOBS" ${NINJA_FLAGS:-} AudioServer CameraServer CdmServer Compositor Hub ImageDecoder MediaServer RequestServer \
    SystemProbe VideoDecoderServer WebContent WebRTCClient UI/Qt/ladybird_build_resource_files
}

zendia() {
  cd /src/Zendia
  CARGO_TARGET_DIR=/src/Build/zendia-target cargo build --release -j "$JOBS" --workspace \
    $(python3 -c 'import sys; sys.path.insert(0, "Meta"); from packaging.linux import ZENDIA_BINARIES as b
print(" ".join(f"--bin {n}" for n in b))')
}

package() {
  cd /src
  python3 Zendia/Meta/zendia.py package tarball --engine-build-dir "$B" \
    --zendia-bin-dir /src/Build/zendia-target/release --output /src/Build/dist
}

# Packed by the AppImage project's own tool, which is downloaded once. It runs unpacked, as a container has no FUSE.
appimage() {
  cd /src
  if [ ! -x /src/Build/tools/appimagetool ]; then
    mkdir -p /src/Build/tools
    curl -sSfL --retry 3 -o /src/Build/tools/appimagetool \
      https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage
    chmod +x /src/Build/tools/appimagetool
  fi
  PATH="/src/Build/tools:$PATH" python3 Zendia/Meta/zendia.py package appimage --engine-build-dir "$B" \
    --zendia-bin-dir /src/Build/zendia-target/release --output /src/Build/dist
}

case "$STAGE" in
  all) deps; engine; zendia; package; appimage ;;
  deps|engine|zendia|package|appimage) "$STAGE" ;;
  *) echo "unknown stage: $STAGE" >&2; exit 2 ;;
esac
