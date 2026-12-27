#!/usr/bin/env bash
# Sets up a Linux -> Windows build (ARCH=aarch64 for Windows on ARM) of the engine and Zendia, from a Visual Studio tree that is already on this disk.
# Nothing in that tree is changed: the sysroot below is a set of links to it.
set -euo pipefail
. "$(dirname "$0")/arch.sh"
VS="${VS:-$HOME/win-cross/vs2026}"
SYSROOT="$WC/sysroot"; WRAP="$WC/wrappers"
MSVC="$(ls "$VS/VC/Tools/MSVC" | sort -V | tail -1)"
SDK="$(ls "$VS/Windows Kits/10/Include" | sort -V | tail -1)"
mkdir -p "$WRAP" "$WC/overlay-ports" "$WC/triplets" "$WC/manifest" "$WC/fake-vc/bin/Hostx64/x64" "$WC/fake-sdk/x64" "$WC/fake-qt6" "$WC/skia-clang/bin" "$WC/skia-clang/lib"

# Linux tells apart names that Windows does not, so every header and library is also linked by its lower-case name and
# by each spelling that the sources use.
python3 -I - "$VS" "$SYSROOT" "$MSVC" "$SDK" "$ROOT" "$VC_ARCH" "$WC" "$@" <<'PY'
import os, re, sys, pathlib
vs, out, msvc, sdk, root, arch, wc, *extra = sys.argv[1:]
vs, out = pathlib.Path(vs), pathlib.Path(out)
trees = [f'VC/Tools/MSVC/{msvc}/include', f'Windows Kits/10/Include/{sdk}']
libs = [f'VC/Tools/MSVC/{msvc}/lib/{arch}', f'Windows Kits/10/Lib/{sdk}/um/{arch}', f'Windows Kits/10/Lib/{sdk}/ucrt/{arch}']
def link(target, at):
    if not os.path.lexists(at):
        os.symlink(target, at)
spelled = {}
def see(name): spelled.setdefault(name.lower(), set()).add(name)
inc = re.compile(r'#\s*include\s*[<"]([^">/\\]+)[">]'); lib = re.compile(r'([A-Za-z0-9_\-]+\.lib)\b', re.I); prag = re.compile(r'comment\s*\(\s*lib\s*,\s*"([^"]+)"')
tops = [pathlib.Path(root) / t for t in ('AK', 'Libraries', 'Services', 'Meta', 'UI')] + [vs / t for t in trees] + [pathlib.Path(e) for e in extra] + [pathlib.Path(wc) / 'vcpkg_installed']
# Spellings used by sources that are not on this disk yet, such as a library's resource file.
for n in ('Winver.h', 'OpenGL32.Lib', 'GlU32.Lib', 'Ws2_32.lib', 'MSVCRT.lib', 'OLDNAMES.lib', 'LIBCMT.lib', 'LIBCPMT.lib', 'MSVCPRT.lib',
          'ObjBase.h', 'T2EmbApi.h', 'FontSub.h', 'BaseTsd.h', 'DbgHelp.lib', 'FontSub.lib', 'Gdi32.lib', 'Ole32.lib', 'OleAut32.lib', 'OpenGL32.lib',
          'User32.lib', 'Usp10.lib'): see(n)
for top in tops:
    for d, dirs, files in os.walk(top):
        for f in files:
            if '.' not in f or f.endswith(('.h', '.hpp', '.c', '.cc', '.cpp', '.cmake', '.gn', '.gni', '.rs', '.inl', '.meson')) or f in ('CMakeLists.txt', 'meson.build'):
                t = open(os.path.join(d, f), errors='ignore').read()
                for n in inc.findall(t) + lib.findall(t): see(n)
                for n in prag.findall(t): see(n if n.lower().endswith('.lib') else n + '.lib')
n = 0
for t in trees + libs:
    for d, dirs, files in os.walk(vs / t):
        rel = pathlib.Path(d).relative_to(vs)
        (out / rel).mkdir(parents=True, exist_ok=True)
        for f in files:
            src = pathlib.Path(d) / f
            for name in {f, f.lower()} | spelled.get(f.lower(), set()):
                link(src, out / rel / name); n += 1
um = out / f'Windows Kits/10/Include/{sdk}/um'
if (um / 'gl').is_dir(): link('gl', um / 'GL')
link('Windows Kits', out / 'WindowsKits')
print('links:', n)
PY

INC="$SYSROOT/VC/Tools/MSVC/$MSVC/include"; KI="$SYSROOT/Windows Kits/10/Include/$SDK"
VL="$SYSROOT/VC/Tools/MSVC/$MSVC/lib/$VC_ARCH"; KL="$SYSROOT/Windows Kits/10/Lib/$SDK"

cat > "$WRAP/clang-cl" <<EOF
#!/usr/bin/env bash
ARGS=()
for arg in "\$@"; do
  case "\$arg" in
    /MDd|-MDd) ARGS+=("/MD") ;;
    /MTd|-MTd) ARGS+=("/MT") ;;
    /W4) ARGS+=("/W4" "-Wno-unused-but-set-global") ;;
    *) ARGS+=("\$arg") ;;
  esac
done
exec /usr/bin/clang-cl --target=$TARGET -fuse-ld=lld /winsysroot "$SYSROOT" "\${ARGS[@]}"
EOF
cat > "$WRAP/lld-link" <<EOF
#!/usr/bin/env bash
set -euo pipefail
if [ "\${1:-}" = "/lib" ] || [ "\${1:-}" = "-lib" ]; then exec /usr/bin/lld-link "\$@"; fi
if [ "\${1:-}" = "-flavor" ] && [ "\${2:-}" = "link" ]; then shift 2; fi
TMP_FILES=()
cleanup() { if [ "\${#TMP_FILES[@]}" -gt 0 ]; then rm -f "\${TMP_FILES[@]}"; fi; }
trap cleanup EXIT
ARGS=()
for arg in "\$@"; do
  case "\$arg" in
    --target=*|m.lib) continue ;;
    @*) rsp="\${arg#@}"
      if [ -f "\$rsp" ] && grep -q -- '--target=' "\$rsp"; then
        tmp=\$(mktemp); TMP_FILES+=("\$tmp"); sed -E 's/--target=[^[:space:]]+//g' "\$rsp" > "\$tmp"; ARGS+=("@\$tmp")
      else ARGS+=("\$arg"); fi ;;
    *) ARGS+=("\$arg") ;;
  esac
done
/usr/bin/lld-link "/winsysroot:$SYSROOT" "\${ARGS[@]}"
EOF
cat > "$WRAP/llvm-lib" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in rcs|rc|cr|crs|-rcs|-rc|-cr|-crs) exec /usr/bin/llvm-ar "$@" ;; esac
exec /usr/bin/llvm-lib "$@"
EOF
cat > "$WRAP/llvm-rc" <<EOF
#!/usr/bin/env bash
ARGS=()
for arg in "\$@"; do case "\$arg" in -clang:*) continue ;; *) ARGS+=("\$arg") ;; esac; done
exec /usr/bin/llvm-rc /I "$INC" /I "$KI/ucrt" /I "$KI/um" /I "$KI/shared" "\${ARGS[@]}"
EOF
# The compiler's own headers come first, as they do on Windows. Microsoft's have the processor's instructions for its own
# compiler, and Clang would call them as functions, which no library has: FFmpeg then leaves out what uses them.
CLANG_ARGS="--target=$TARGET -fms-runtime-lib=dll -fuse-ld=lld -isystem \"$(clang -print-resource-dir)/include\" -isystem \"$INC\" -isystem \"$KI/ucrt\" -isystem \"$KI/um\" -isystem \"$KI/shared\" -L\"$VL\" -L\"$KL/ucrt/$VC_ARCH\" -L\"$KL/um/$VC_ARCH\" -D_CRT_SECURE_NO_WARNINGS -Wno-unused-command-line-argument"
cat > "$WRAP/win-clang" <<EOF
#!/usr/bin/env bash
args=(); libdirs=(".")
for arg in "\$@"; do case "\$arg" in -L*) libdirs+=("\${arg#-L}") ;; esac; done
for arg in "\$@"; do
  case "\$arg" in
    -Wl,--enable-auto-image-base) continue ;;
    -Wl,--out-implib=*) args+=("-Wl,/implib:\${arg#-Wl,--out-implib=}") ;;
    -Wl,--output-def=*) args+=("-Wl,/def:\${arg#-Wl,--output-def=}") ;;
    -l*) name="\${arg#-l}"; found=""
      for d in "\${libdirs[@]}"; do if [ -f "\$d/lib\${name}.dll.a" ]; then found="\$d/lib\${name}.dll.a"; break; fi; done
      if [ -n "\$found" ]; then args+=("\$found"); else args+=("\$arg"); fi ;;
    *) args+=("\$arg") ;;
  esac
done
exec /usr/bin/clang $CLANG_ARGS "\${args[@]}"
EOF
printf '#!/usr/bin/env bash\nexec /usr/bin/clang++ %s "$@"\n' "$CLANG_ARGS" > "$WRAP/win-clang++"
cat > "$WRAP/win-windres" <<EOF
#!/usr/bin/env bash
exec /usr/bin/llvm-windres --target=$TARGET -I "$INC" -I "$KI/ucrt" -I "$KI/um" -I "$KI/shared" "\$@"
EOF
find "$WRAP" -maxdepth 1 -type f -exec chmod +x {} +
for l in link link.exe LINK.EXE; do ln -sf lld-link "$WRAP/$l"; done
ln -sf llvm-lib "$WRAP/lib.exe"; ln -sf llvm-rc "$WRAP/rc.exe"; ln -sf /usr/bin/llvm-mt "$WRAP/mt.exe"
ln -sfn "$WRAP/lld-link" "$WC/fake-vc/bin/Hostx64/x64/link.exe"; ln -sfn /usr/bin/llvm-mt "$WC/fake-sdk/x64/mt.exe"
ln -sf "$WRAP/clang-cl" "$WC/skia-clang/bin/clang-cl"; ln -sf "$WRAP/lld-link" "$WC/skia-clang/bin/lld-link"; ln -sfn /usr/lib/clang "$WC/skia-clang/lib/clang"

cat > "$WC/windows-$VC_ARCH-toolchain.cmake" <<EOF
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR $PROCESSOR)
set(CMAKE_CROSSCOMPILING TRUE)
set(CMAKE_C_COMPILER "$WRAP/clang-cl" CACHE FILEPATH "" FORCE)
set(CMAKE_CXX_COMPILER "$WRAP/clang-cl" CACHE FILEPATH "" FORCE)
set(CMAKE_LINKER "$WRAP/lld-link" CACHE FILEPATH "" FORCE)
set(CMAKE_AR "$WRAP/llvm-lib" CACHE FILEPATH "" FORCE)
set(CMAKE_RC_COMPILER "$WRAP/llvm-rc" CACHE FILEPATH "" FORCE)
set(CMAKE_MT "/usr/bin/llvm-mt" CACHE FILEPATH "" FORCE)
set(CMAKE_C_COMPILER_TARGET "$TARGET")
set(CMAKE_CXX_COMPILER_TARGET "$TARGET")
set(CMAKE_NINJA_CMCLDEPS_RC OFF CACHE BOOL "" FORCE)
set(CMAKE_TRY_COMPILE_CONFIGURATION Release)
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreadedDLL" CACHE STRING "" FORCE)
set(CMAKE_C_FLAGS_DEBUG "/MD /O2 /DNDEBUG" CACHE STRING "" FORCE)
set(CMAKE_CXX_FLAGS_DEBUG "/MD /O2 /DNDEBUG" CACHE STRING "" FORCE)
EOF
cat > "$WC/meson-$TRIPLET.ini" <<EOF
[binaries]
c = '$WRAP/clang-cl'
cpp = '$WRAP/clang-cl'
ar = '$WRAP/llvm-lib'
windres = '$WRAP/win-windres'
nasm = 'nasm'
[host_machine]
system = 'windows'
cpu_family = '$ARCH'
cpu = '$ARCH'
endian = 'little'
EOF
cat > "$WC/meson-native-linux.ini" <<'EOF'
[binaries]
c = '/usr/bin/gcc'
cpp = '/usr/bin/g++'
ar = '/usr/bin/ar'
c_ld = 'bfd'
cpp_ld = 'bfd'
[built-in options]
c_args = []
c_link_args = []
cpp_args = []
cpp_link_args = []
EOF
cat > "$WC/triplets/$TRIPLET.cmake" <<EOF
set(VCPKG_TARGET_ARCHITECTURE $VC_ARCH)
set(VCPKG_CRT_LINKAGE dynamic)
set(VCPKG_LIBRARY_LINKAGE dynamic)
set(VCPKG_CHAINLOAD_TOOLCHAIN_FILE "$WC/windows-$VC_ARCH-toolchain.cmake")
set(VCPKG_MESON_CROSS_FILE "$WC/meson-$TRIPLET.ini")
set(VCPKG_BUILD_TYPE release)
if (PORT STREQUAL "openssl")
    string(APPEND VCPKG_LINKER_FLAGS " /DELAYLOAD:user32.dll delayimp.lib")
endif()
EOF
cat > "$WC/fake-qt6/Qt6ConfigVersion.cmake" <<'EOF'
set(PACKAGE_VERSION "6.10.0")
set(PACKAGE_VERSION_COMPATIBLE TRUE)
set(PACKAGE_VERSION_EXACT TRUE)
EOF
cat > "$WC/fake-qt6/Qt6Config.cmake" <<'EOF'
# Zendia draws its own window: the engine's helpers are built without Qt.
set(Qt6_FOUND TRUE)
set(Qt6_VERSION "6.10.0")
foreach(_comp IN ITEMS Core Gui Widgets Network Svg)
  set(Qt6${_comp}_FOUND TRUE)
  if(NOT TARGET Qt6::${_comp})
    add_library(Qt6::${_comp} INTERFACE IMPORTED)
  endif()
  if(NOT TARGET Qt::${_comp})
    add_library(Qt::${_comp} ALIAS Qt6::${_comp})
  endif()
endforeach()
function(qt_standard_project_setup)
endfunction()
function(qt_add_executable target_name)
  add_executable(${target_name} ${ARGN})
endfunction()
function(qt_generate_deploy_script)
  cmake_parse_arguments(ARG "" "TARGET;OUTPUT_SCRIPT;CONTENT" "" ${ARGN})
  set(${ARG_OUTPUT_SCRIPT} "${CMAKE_CURRENT_BINARY_DIR}/noop_deploy.cmake" PARENT_SCOPE)
  file(WRITE "${CMAKE_CURRENT_BINARY_DIR}/noop_deploy.cmake" "")
endfunction()
EOF
python3 -I - "$ROOT/vcpkg.json" "$WC/manifest/vcpkg.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
name = lambda x: x if isinstance(x, str) else x.get('name', '')
d['dependencies'] = [x for x in d['dependencies'] if not name(x).startswith('qt')]
json.dump(d, open(sys.argv[2], 'w'), indent=2)
PY
cat > "$WC/env.sh" <<EOF
export PATH="$WRAP:\$PATH"
export VCPKG_ROOT="$ROOT/Build/vcpkg-release"
export VCToolsInstallDir="$WC/fake-vc" WindowsSdkVerBinPath="$WC/fake-sdk"
export VCINSTALLDIR="$SYSROOT/VC" WindowsSdkDir="$SYSROOT/Windows Kits/10/" WindowsSDKVersion="$SDK"
export VCPKG_BINARY_SOURCES="clear;files,$SHARED/binary-cache,readwrite"
export X_VCPKG_ASSET_SOURCES="clear;x-azurl,https://vcpkg-assets.ladybird.org/source-assets/,,read"
export INCLUDE="$INC;$KI/ucrt;$KI/um;$KI/shared;$KI/winrt;$KI/cppwinrt"
export LIB="$VL;$KL/ucrt/$VC_ARCH;$KL/um/$VC_ARCH"
export CC_$TARGET_ENV="$WRAP/clang-cl" CXX_$TARGET_ENV="$WRAP/clang-cl" CXXFLAGS_$TARGET_ENV="/EHsc"
export AR_$TARGET_ENV="$WRAP/llvm-lib" CARGO_TARGET_${TARGET_ENV^^}_LINKER="$WRAP/lld-link"
MSVC=$MSVC SDK=$SDK
EOF
mkdir -p "$SHARED/binary-cache"
echo "ready: MSVC $MSVC, SDK $SDK"
