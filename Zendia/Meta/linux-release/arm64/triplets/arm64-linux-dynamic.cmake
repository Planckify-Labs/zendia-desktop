# The engine's own triplet, with the compilers and the system libraries for ARM.
include("${CMAKE_CURRENT_LIST_DIR}/../../../../../Meta/CMake/vcpkg/release-triplets/arm64-linux-dynamic.cmake")
set(VCPKG_CHAINLOAD_TOOLCHAIN_FILE "${CMAKE_CURRENT_LIST_DIR}/../toolchain.cmake")
set(ENV{CC} /usr/local/arm64/clang)
set(ENV{CXX} /usr/local/arm64/clang++)
set(ENV{PKG_CONFIG_LIBDIR} /usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig)
# vcpkg leaves this to the triplet for ports built with configure and make.
set(VCPKG_MAKE_BUILD_TRIPLET "--host=aarch64-linux-gnu")
