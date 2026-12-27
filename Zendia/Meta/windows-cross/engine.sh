#!/usr/bin/env bash
# Configures and builds the engine's programs for Windows. The libraries (deps.sh) come first, and for ARM also the engine
# for x86_64, from the same sources.
#
# PROFILE=FILE optimizes the engine for x86_64 at link time and with that profile, one for Windows from engine_profile.py.
# ARM gets neither: nothing here can test it.
# ENGINE_DIR=FOLDER builds there. For ARM, X64_ENGINE_DIR=FOLDER is where the engine for x86_64 was built.
set -euo pipefail
. "$(dirname "$0")/arch.sh"
. "$WC/env.sh"
python3 "$ROOT/Zendia/Meta/check_closure_captures.py"
RUST="$(dirname "$(rustup which --toolchain 1.98.0 cargo)")"
INSTALLED="$WC/vcpkg_installed"
export PKG_CONFIG_LIBDIR="$INSTALLED/$TRIPLET/lib/pkgconfig:$INSTALLED/$TRIPLET/share/pkgconfig" PKG_CONFIG_PATH="$INSTALLED/$TRIPLET/lib/pkgconfig:$INSTALLED/$TRIPLET/share/pkgconfig"

# Clang's runtime for Windows is no part of a Linux clang; Rust's build of the same functions stands in for it.
RT="$WC/sysroot/VC/Tools/MSVC/$MSVC/lib/$VC_ARCH/clang_rt.builtins-$ARCH.lib"
# Newer Visual Studio trees carry a library of this name without the 128-bit routines, linked into the sysroot by
# setup.sh. The link is removed, never written through.
if [ -L "$RT" ] || [ ! -e "$RT" ]; then
  rm -f "$RT"
  T="$(mktemp -d)"
  (cd "$T" && llvm-ar x "$RUST/../lib/rustlib/$TARGET/lib/"libcompiler_builtins-*.rlib && rm -f lib.rmeta lib.rmeta-link && /usr/bin/llvm-lib /machine:$VC_ARCH "/out:$RT" ./*.o)
  rm -rf "$T"
fi
# The packager takes the libraries from here.
mkdir -p "$B"; ln -sfn "$INSTALLED" "$B/vcpkg_installed"
EXTRA=()
if [ "$ARCH" = aarch64 ]; then
  # Nothing here runs a Windows program for ARM. What the build runs is the style sheet compiler, and the one that was
  # built for x86_64 writes the same files.
  X64_TOOL="${X64_ENGINE_DIR:-$ROOT/Build/release-windows}/bin/ua_stylesheet_compiler.exe"
  [ "$(head -c2 "$X64_TOOL" 2>/dev/null)" = '#!' ] || { echo "build the engine for x86_64 first: $X64_TOOL is missing" >&2; exit 1; }
  cat > "$WC/run-on-this-computer.sh" <<EOF
#!/usr/bin/env bash
case "\$1" in
  */ua_stylesheet_compiler.exe) shift; exec "$X64_TOOL" "\$@" ;;
  *.exe) echo "\$1 is a program for Windows on ARM and can't run here" >&2; exit 1 ;;
  *) exec "\$@" ;;
esac
EOF
  chmod +x "$WC/run-on-this-computer.sh"
  EXTRA=(-DCMAKE_CROSSCOMPILING_EMULATOR="$WC/run-on-this-computer.sh")
fi
if [ -n "${PROFILE:-}" ] && [ "$ARCH" = x86_64 ]; then
  PROFILE="$(realpath "$PROFILE")"
  # Cargo shows nobody the warning of a profile that rustc can't read.
  T="$(mktemp -d)"; echo 'pub fn it() {}' > "$T/it.rs"
  "$RUST/rustc" --crate-type lib --target "$TARGET" -Cprofile-use="$PROFILE" -Dwarnings "$T/it.rs" --out-dir "$T" 2> "$T/said" || true
  if [ -s "$T/said" ]; then cat "$T/said" >&2; rm -rf "$T"; exit 1; fi
  rm -rf "$T"
  # Without nochecks, the Control Flow Guard of the C++ code spreads to all Rust code that takes in some of it. LLVM gets
  # it wrong for functions with the System V convention, as JIT code has: on Windows, every page crashed that ran some.
  # Ladybird sets these for Rust itself where it knows how. The profile has no C++ in it, so C++ only gets the first.
  EXTRA+=(-DLADYBIRD_ENABLE_LTO=ON -DLAGOM_LINK_POOL_SIZE=2 "-DRUSTC_TARGET_LTO_FLAGS=-Clinker-plugin-lto -Ccontrol-flow-guard=nochecks"
    -DCMAKE_NM="$ROOT/Zendia/Meta/windows-cross/list_bitcode_symbols.py"
    -DRUSTC_TARGET_PGO_FLAGS="-Cprofile-use=$PROFILE")
fi
cmake -S "$ROOT" -B "$B" -G Ninja "${EXTRA[@]}" -DCMAKE_BUILD_TYPE=Release -DCMAKE_MAKE_PROGRAM=/usr/bin/ninja \
  -DCMAKE_TOOLCHAIN_FILE="$VCPKG_ROOT/scripts/buildsystems/vcpkg.cmake" -DVCPKG_MANIFEST_MODE=OFF \
  -DVCPKG_INSTALLED_DIR="$INSTALLED" -DVCPKG_TARGET_TRIPLET="$TRIPLET" \
  -DVCPKG_CHAINLOAD_TOOLCHAIN_FILE="$WC/windows-$VC_ARCH-toolchain.cmake" -DVCPKG_APPLOCAL_DEPS=OFF \
  -DCMAKE_PREFIX_PATH="$INSTALLED/$TRIPLET" -DQt6_DIR="$WC/fake-qt6" -DPython3_EXECUTABLE=/usr/bin/python3 \
  -DCMAKE_PROJECT_ladybird_INCLUDE="$ROOT/Zendia/Meta/windows-identity.cmake" \
  -DLADYBIRD_BUILD_QT=OFF -DENABLE_GUI_TARGETS=ON -DCMAKE_SKIP_INSTALL_RULES=ON -DLADYBIRD_ENABLE_SPARKLE=OFF -DLADYBIRD_ENABLE_UPDATE_CHECK=OFF \
  -DLADYBIRD_BASELINE_CPU_TARGET=ON -DBUILD_TESTING=OFF -DZENDIA_WIDEVINE=ON \
  -DRUST_TARGET_TRIPLE="$TARGET" -DRUST_CARGO="$RUST/cargo" -DRUST_RUSTC="$RUST/rustc"
[ "${1:-}" = --configure ] && exit 0

if [ "$ARCH" = x86_64 ]; then
# The build runs one of its own programs, the style sheet compiler, and here that is a Windows program. It is built first
# and then run through Wine, which gets a home of its own so that it writes nothing into the real one.
WINE="${WINE:-$HOME/win-cross/wine/bin/wine}"
TOOL="$B/bin/ua_stylesheet_compiler.exe"
# Asked for on its own every time: after a change in what it links, ninja writes the program over the script below, and
# would go on to run it in the same build.
ninja -C "$B" -j "${JOBS:-12}" bin/ua_stylesheet_compiler.exe
if [ "$(head -c2 "$TOOL" 2>/dev/null)" != '#!' ]; then
  mv "$TOOL" "$B/ua_stylesheet_compiler.real.exe"
  CRT="$(ls -d "${VS:-$HOME/win-cross/vs2026}"/VC/Redist/MSVC/*/x64/*CRT | head -1)"
  mkdir -p "$WC/wine-home"
  cat > "$TOOL" <<EOF
#!/usr/bin/env bash
unset DISPLAY WAYLAND_DISPLAY
export HOME="$WC/wine-home" XDG_CONFIG_HOME="$WC/wine-home/config" XDG_DATA_HOME="$WC/wine-home/data" WINEPREFIX="$WC/wine-home/prefix"
export WINEDEBUG=-all WINEDLLOVERRIDES="winemenubuilder.exe,mscoree,mshtml=" WINEPATH="Z:$B/bin;Z:$INSTALLED/$TRIPLET/bin;Z:$CRT"
exec "$WINE" "$B/ua_stylesheet_compiler.real.exe" "\$@"
EOF
  chmod +x "$TOOL"
fi
fi
ninja -C "$B" -j "${JOBS:-12}" -k 0 AudioServer CameraServer CdmServer Compositor Hub ImageDecoder MediaServer \
  RequestServer SystemProbe VideoDecoderServer WebContent WebRTCClient UI/Qt/ladybird_build_resource_files
if [ "$ARCH" = x86_64 ]; then
  python3 "$ROOT/Zendia/Meta/windows-cross/check_dead_ends.py" "$B"/bin/lagom-*.dll "$B"/bin/ladybird-{render,hub,gpu,net}.exe
fi
