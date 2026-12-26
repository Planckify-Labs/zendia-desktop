# Builds for 64-bit ARM Linux in the image of the Dockerfile next to this. Used for the libraries and for the engine.
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
set(CMAKE_C_COMPILER /usr/local/arm64/clang)
set(CMAKE_CXX_COMPILER /usr/local/arm64/clang++)
set(CMAKE_ASM_COMPILER /usr/local/arm64/clang)
set(CMAKE_AR /usr/bin/aarch64-linux-gnu-ar CACHE FILEPATH "")
set(CMAKE_RANLIB /usr/bin/aarch64-linux-gnu-ranlib CACHE FILEPATH "")
set(CMAKE_STRIP /usr/bin/aarch64-linux-gnu-strip CACHE FILEPATH "")
# The build runs some of the programs it has just built.
set(CMAKE_CROSSCOMPILING_EMULATOR /usr/bin/qemu-aarch64-static)
# vcpkg passes the flags of its ports through its own toolchain file.
include(/src/Build/vcpkg-release/scripts/toolchains/linux.cmake)
