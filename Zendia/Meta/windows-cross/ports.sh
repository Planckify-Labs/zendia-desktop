#!/usr/bin/env bash
# Copies of the vcpkg ports that need help to build for Windows on Linux.
set -euo pipefail
. "$(dirname "$0")/arch.sh"; P="$WC/overlay-ports"; UP="$ROOT/Meta/CMake/vcpkg/overlay-ports"
. "$WC/env.sh"
rm -rf "$P"; mkdir -p "$P"
for p in icu libpsl libvpx skia; do cp -a "$UP/$p" "$P/$p"; done
for pt in openssl:e4315229b7682bd886132fa1b1d68217db887098 libwebp:c2ed152baa0795e889f73476fd0bc8e35dafd40b; do
  mkdir "$P/${pt%%:*}"; git -C "$VCPKG_ROOT" archive "${pt#*:}" | tar -x -C "$P/${pt%%:*}"
done
cp "$ROOT"/Zendia/Meta/windows-cross/port-files/cross-linux.{conf,cmake} "$P/openssl/windows/"
install -m755 "$ROOT/Zendia/Meta/windows-cross/port-files/pkgdata-win-cross.sh" "$P/icu/"
python3 -I - "$P" "$WC" "$MSVC" "$SDK" <<'PY'
import sys
P, WC, MSVC, SDK = sys.argv[1:]
def edit(port, *pairs):
    p = f'{P}/{port}/portfile.cmake'; t = open(p).read()
    for old, new in pairs:
        assert old in t, (port, old); t = t.replace(old, new, 1)
    open(p, 'w').write(t)
edit('openssl', ('''    include("${CMAKE_CURRENT_LIST_DIR}/windows/portfile.cmake")''', '''    if(CMAKE_HOST_WIN32)
        include("${CMAKE_CURRENT_LIST_DIR}/windows/portfile.cmake")
    else()
        include("${CMAKE_CURRENT_LIST_DIR}/windows/cross-linux.cmake")
    endif()'''))
edit('icu', ('''    list(APPEND CONFIGURE_OPTIONS ac_cv_lib_m_floor=no)
''', '''    list(APPEND CONFIGURE_OPTIONS ac_cv_lib_m_floor=no)
    if(CMAKE_HOST_UNIX)
        list(APPEND CONFIGURE_OPTIONS --disable-extras)
        vcpkg_list(APPEND BUILD_OPTIONS "\\"PKGDATA=${CMAKE_CURRENT_LIST_DIR}/pkgdata-win-cross.sh ${CURRENT_HOST_INSTALLED_DIR}/tools/icu/bin/pkgdata\\"")
    endif()
'''))
edit('libpsl', ('vcpkg_configure_meson(\n', f'''if(VCPKG_TARGET_IS_WINDOWS AND CMAKE_HOST_UNIX)
    set(VCPKG_MESON_NATIVE_FILE "{WC}/meson-native-linux.ini")
endif()

vcpkg_configure_meson(
'''))
edit('libwebp', ('        ${FEATURE_OPTIONS}\n', '''        ${FEATURE_OPTIONS}
        -DCMAKE_IGNORE_PREFIX_PATH=/usr
        -DCMAKE_DISABLE_FIND_PACKAGE_TIFF=ON
'''))
edit('skia', ('string(REGEX REPLACE "[\\\\]\\$" "" WIN_VC', 'string(REGEX REPLACE "[/\\\\\\\\]\\$" "" WIN_VC'),
     ('string(REGEX REPLACE "[\\\\]\\$" "" WIN_SDK "$ENV{WindowsSdkDir}")', '''string(REGEX REPLACE "[/\\\\\\\\]\\$" "" WIN_SDK "$ENV{WindowsSdkDir}")
    if(CMAKE_HOST_UNIX)
        string(REPLACE "Windows Kits" "WindowsKits" WIN_SDK "${WIN_SDK}")
    endif()'''),
     ('    if(VCPKG_DETECTED_CMAKE_CXX_COMPILER_ID STREQUAL "Clang")', f'''    if(CMAKE_HOST_UNIX)
        string(APPEND OPTIONS " win_toolchain_version=\\"{MSVC}\\"")
        string(APPEND OPTIONS " win_sdk_version=\\"{SDK}\\"")
        string(APPEND OPTIONS " clang_win=\\"{WC}/skia-clang\\"")
    elseif(VCPKG_DETECTED_CMAKE_CXX_COMPILER_ID STREQUAL "Clang")'''))
edit('libvpx', ('if(VCPKG_TARGET_IS_WINDOWS AND NOT VCPKG_TARGET_IS_MINGW)', '''if(VCPKG_TARGET_IS_WINDOWS AND NOT VCPKG_TARGET_IS_MINGW AND NOT CMAKE_HOST_WIN32)
    set(BUILD_DIR "${CURRENT_BUILDTREES_DIR}/${TARGET_TRIPLET}-rel")
    file(REMOVE_RECURSE "${BUILD_DIR}")
    file(MAKE_DIRECTORY "${BUILD_DIR}")
    if(VCPKG_TARGET_ARCHITECTURE STREQUAL "x64")
        # The encoder calls these two functions unless it is built with GCC, and only a Visual Studio project has them.
        vcpkg_replace_string("${SOURCE_PATH}/vpx_ports/vpx_ports.mk" "$(CONFIG_MSVS) += float_control_word.asm" "yes += float_control_word.asm")
    endif()
    set(ENV{CC} "win-clang")
    set(ENV{CXX} "win-clang++")
    set(ENV{LD} "win-clang")
    set(ENV{AR} "llvm-ar")
    set(ENV{STRIP} "llvm-strip")
    set(ENV{CFLAGS} "-O2")
    set(ENV{CXXFLAGS} "-O2")
    set(CROSS_OPTS --target=x86_64-win64-gcc --as=nasm --disable-examples --disable-tools --disable-docs --disable-unit-tests --disable-dependency-tracking --enable-pic --enable-static --disable-shared --prefix=${CURRENT_PACKAGES_DIR})
    if("realtime" IN_LIST FEATURES)
        list(APPEND CROSS_OPTS --enable-realtime-only)
    endif()
    if("highbitdepth" IN_LIST FEATURES)
        list(APPEND CROSS_OPTS --enable-vp9-highbitdepth)
    endif()
    vcpkg_execute_required_process(COMMAND ${BASH} --noprofile --norc "${SOURCE_PATH}/configure" ${CROSS_OPTS} WORKING_DIRECTORY "${BUILD_DIR}" LOGNAME configure-${TARGET_TRIPLET}-rel)
    vcpkg_execute_required_process(COMMAND make -j${VCPKG_CONCURRENCY} WORKING_DIRECTORY "${BUILD_DIR}" LOGNAME build-${TARGET_TRIPLET}-rel)
    vcpkg_execute_required_process(COMMAND make install WORKING_DIRECTORY "${BUILD_DIR}" LOGNAME install-${TARGET_TRIPLET}-rel)
    if(EXISTS "${CURRENT_PACKAGES_DIR}/lib/libvpx.a")
        file(RENAME "${CURRENT_PACKAGES_DIR}/lib/libvpx.a" "${CURRENT_PACKAGES_DIR}/lib/vpx.lib")
    endif()
    set(LIBVPX_PREFIX "${CURRENT_INSTALLED_DIR}")
    configure_file("${CMAKE_CURRENT_LIST_DIR}/vpx.pc.in" "${CURRENT_PACKAGES_DIR}/lib/pkgconfig/vpx.pc" @ONLY)
elseif(VCPKG_TARGET_IS_WINDOWS AND NOT VCPKG_TARGET_IS_MINGW)'''))
PY
if [ "$ARCH" = aarch64 ]; then
  for p in ffmpeg mimalloc; do cp -a "$UP/$p" "$P/$p"; done
  for pt in opus:63d615e768adfa3b03dc58d1f1fe3712b90de5f6 libyuv:557f40e7241d91a80b55f849a18376613c45f13a; do
    mkdir "$P/${pt%%:*}"; git -C "$VCPKG_ROOT" archive "${pt#*:}" | tar -x -C "$P/${pt%%:*}"
  done
  python3 -I - "$P" <<'PY'
import sys
P = sys.argv[1]
def edit(file, *pairs):
    t = open(f'{P}/{file}').read()
    for old, new in pairs:
        assert old in t, (file, old); t = t.replace(old, new, 1)
    open(f'{P}/{file}', 'w').write(t)
edit('openssl/windows/cross-linux.conf', ('"x86_64"', '"aarch64"'), ('"mingw64"', '"win64"'))
edit('icu/pkgdata-win-cross.sh', ('--target=x86_64-', '--target=aarch64-'), ('/MACHINE:X64', '/MACHINE:ARM64'))
edit('libvpx/portfile.cmake', ('--target=x86_64-win64-gcc --as=nasm', '--target=arm64-win64-gcc'))
# Microsoft's assembler for ARM runs on Windows only. Clang's reads the same files, without a translation.
edit('ffmpeg/portfile.cmake', ('        vcpkg_find_acquire_program(GASPREPROCESSOR)', '        string(APPEND OPTIONS " --as=win-clang")\n        vcpkg_find_acquire_program(GASPREPROCESSOR)'))
# As on Linux, so that it runs on every ARM computer that the rest does.
edit('mimalloc/portfile.cmake', ('if(VCPKG_TARGET_IS_LINUX)', 'if(VCPKG_TARGET_IS_LINUX OR VCPKG_TARGET_IS_WINDOWS)'))
# Every 64-bit ARM processor has NEON. These look for it in ways that are for 32-bit ARM or for Microsoft's compiler: opus
# asks the processor with instructions of the former, libwebp passes a flag of it, and libyuv leaves its NEON code out.
edit('opus/portfile.cmake', ('set(ADDITIONAL_OPUS_OPTIONS "")', '''set(ADDITIONAL_OPUS_OPTIONS -DOPUS_PRESUME_NEON=ON -DOPUS_MAY_HAVE_NEON=OFF)
vcpkg_replace_string("${SOURCE_PATH}/CMakeLists.txt" "OPUS_ARM_PRESUME_NEON_INTR)" "OPUS_ARM_PRESUME_NEON_INTR OPUS_ARM_MAY_HAVE_NEON_INTR)")'''))
features = 'vcpkg_check_features(OUT_FEATURE_OPTIONS FEATURE_OPTIONS\n'
edit('libwebp/portfile.cmake', (features, 'vcpkg_replace_string("${SOURCE_PATH}/cmake/cpu.cmake" "-mfpu=neon;" ";")\n\n' + features))
edit('libyuv/portfile.cmake', (features, 'vcpkg_replace_string("${SOURCE_PATH}/CMakeLists.txt" "if(NOT MSVC)" "if(TRUE)")\n\n' + features))
PY
fi
echo 'ports ready'
