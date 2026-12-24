# The oldest Linux Zendia supports, with the compilers the engine needs and it does not have. Only tools live in the
# image: sources are mounted read-only, and everything built goes to a folder of the host's (see build.sh).
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
 && curl -fsSL https://apt.llvm.org/llvm-snapshot.gpg.key | gpg --dearmor -o /usr/share/keyrings/llvm.gpg \
 && curl -fsSL https://apt.kitware.com/keys/kitware-archive-latest.asc | gpg --dearmor -o /usr/share/keyrings/kitware.gpg \
 && echo "deb [signed-by=/usr/share/keyrings/llvm.gpg] https://apt.llvm.org/jammy/ llvm-toolchain-jammy-22 main" > /etc/apt/sources.list.d/llvm.list \
 && echo "deb [signed-by=/usr/share/keyrings/kitware.gpg] https://apt.kitware.com/ubuntu/ jammy main" > /etc/apt/sources.list.d/kitware.list \
 && apt-get update && apt-get install -y --no-install-recommends \
    clang-22 lld-22 llvm-22 libclang-22-dev libstdc++-12-dev \
    cmake ninja-build make git zip unzip tar xz-utils pkg-config nasm bison flex gperf \
    autoconf autoconf-archive automake libtool gettext patchelf file \
    python3 python3-venv glslang-tools fonts-liberation2 \
    libvulkan-dev libasound2-dev libdbus-1-dev libdrm-dev libegl1-mesa-dev libfontconfig-dev libfreetype-dev libgbm-dev \
    libgl1-mesa-dev libncurses-dev libpipewire-0.3-dev libpulse-dev libudev-dev libwayland-dev wayland-protocols \
    libx11-dev libx11-xcb-dev libxcb1-dev libxcb-icccm4-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libxcursor-dev libxext-dev libxi-dev libxkbcommon-dev libxkbcommon-x11-dev libxrandr-dev libxrender-dev \
    libxtst-dev libxdamage-dev libxcomposite-dev libxfixes-dev \
 && apt-get clean && rm -rf /var/lib/apt/lists/*
# vcpkg drops CC and CXX for some ports, which then look for `cc`: there is no GCC here to answer.
RUN ln -s /usr/bin/clang-22 /usr/local/bin/cc && ln -s /usr/bin/clang++-22 /usr/local/bin/c++
ENV PATH=/usr/lib/llvm-22/bin:$PATH LIBCLANG_PATH=/usr/lib/llvm-22/lib CC=clang-22 CXX=clang++-22
# The AppImage's icons are drawn from the SVG, and appimagetool checks the desktop entry.
RUN apt-get update && apt-get install -y --no-install-recommends librsvg2-bin desktop-file-utils && rm -rf /var/lib/apt/lists/*
