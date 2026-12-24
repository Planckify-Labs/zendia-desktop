#!/usr/bin/env bash
# Configures and builds the engine's programs for Windows. The libraries (deps.sh) come first.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"; ROOT="$(cd "$HERE/../../.." && pwd)"; WC="$ROOT/Build/win-cross"; B="$ROOT/Build/release-windows"
. "$WC/env.sh"
python3 "$ROOT/Zendia/Meta/check_closure_captures.py"
RUST="$(dirname "$(rustup which --toolchain 1.98.0 cargo)")"
INSTALLED="$WC/vcpkg_installed"
export PKG_CONFIG_LIBDIR="$INSTALLED/x64-windows/lib/pkgconfig:$INSTALLED/x64-windows/share/pkgconfig" PKG_CONFIG_PATH="$INSTALLED/x64-windows/lib/pkgconfig:$INSTALLED/x64-windows/share/pkgconfig"

# Clang's runtime for Windows is no part of a Linux clang; Rust's build of the same functions stands in for it.
RT="$WC/sysroot/VC/Tools/MSVC/$MSVC/lib/x64/clang_rt.builtins-x86_64.lib"
# Newer Visual Studio trees carry a library of this name without the 128-bit routines, linked into the sysroot by
# setup.sh. The link is removed, never written through.
if [ -L "$RT" ] || [ ! -e "$RT" ]; then
  rm -f "$RT"
  T="$(mktemp -d)"
  (cd "$T" && llvm-ar x "$RUST/../lib/rustlib/x86_64-pc-windows-msvc/lib/"libcompiler_builtins-*.rlib && rm -f lib.rmeta lib.rmeta-link && /usr/bin/llvm-lib /machine:x64 "/out:$RT" ./*.o)
  rm -rf "$T"
fi
cmake -S "$ROOT" -B "$B" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_MAKE_PROGRAM=/usr/bin/ninja \
  -DCMAKE_TOOLCHAIN_FILE="$VCPKG_ROOT/scripts/buildsystems/vcpkg.cmake" -DVCPKG_MANIFEST_MODE=OFF \
  -DVCPKG_INSTALLED_DIR="$INSTALLED" -DVCPKG_TARGET_TRIPLET=x64-windows \
  -DVCPKG_CHAINLOAD_TOOLCHAIN_FILE="$WC/windows-x64-toolchain.cmake" -DVCPKG_APPLOCAL_DEPS=OFF \
  -DCMAKE_PREFIX_PATH="$INSTALLED/x64-windows" -DQt6_DIR="$WC/fake-qt6" -DPython3_EXECUTABLE=/usr/bin/python3 \
  -DCMAKE_PROJECT_ladybird_INCLUDE="$ROOT/Zendia/Meta/windows-identity.cmake" \
  -DLADYBIRD_BUILD_QT=OFF -DENABLE_GUI_TARGETS=ON -DCMAKE_SKIP_INSTALL_RULES=ON -DLADYBIRD_ENABLE_SPARKLE=OFF -DLADYBIRD_ENABLE_UPDATE_CHECK=OFF \
  -DLADYBIRD_BASELINE_CPU_TARGET=ON -DBUILD_TESTING=OFF -DZENDIA_WIDEVINE=ON \
  -DRUST_TARGET_TRIPLE=x86_64-pc-windows-msvc -DRUST_CARGO="$RUST/cargo" -DRUST_RUSTC="$RUST/rustc"
[ "${1:-}" = --configure ] && exit 0

# The build runs one of its own programs, the style sheet compiler, and here that is a Windows program. It is built first
# and then run through Wine, which gets a home of its own so that it writes nothing into the real one.
WINE="${WINE:-$HOME/win-cross/wine/bin/wine}"
TOOL="$B/bin/ua_stylesheet_compiler.exe"
# Asked for on its own every time: after a change in what it links, ninja writes the program over the script below, and
# would go on to run it in the same build.
ninja -C "$B" -j "${JOBS:-12}" bin/ua_stylesheet_compiler.exe
if [ "$(head -c2 "$TOOL" 2>/dev/null)" != '#!' ]; then
  mv "$TOOL" "$WC/ua_stylesheet_compiler.real.exe"
  CRT="$(ls -d "${VS:-$HOME/win-cross/vs2026}"/VC/Redist/MSVC/*/x64/*CRT | head -1)"
  mkdir -p "$WC/wine-home"
  cat > "$TOOL" <<EOF
#!/usr/bin/env bash
unset DISPLAY WAYLAND_DISPLAY
export HOME="$WC/wine-home" XDG_CONFIG_HOME="$WC/wine-home/config" XDG_DATA_HOME="$WC/wine-home/data" WINEPREFIX="$WC/wine-home/prefix"
export WINEDEBUG=-all WINEDLLOVERRIDES="winemenubuilder.exe,mscoree,mshtml=" WINEPATH="Z:$B/bin;Z:$INSTALLED/x64-windows/bin;Z:$CRT"
exec "$WINE" "$WC/ua_stylesheet_compiler.real.exe" "\$@"
EOF
  chmod +x "$TOOL"
fi
exec ninja -C "$B" -j "${JOBS:-12}" -k 0 AudioServer CameraServer CdmServer Compositor Hub ImageDecoder MediaServer \
  RequestServer SystemProbe VideoDecoderServer WebContent WebRTCClient UI/Qt/ladybird_build_resource_files
