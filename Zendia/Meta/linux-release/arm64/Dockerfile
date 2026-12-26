# The image of the Linux release (see Dockerfile) with what it takes to build for 64-bit ARM on an x86-64 computer: the
# same system libraries for ARM next to its own, and an emulator for the programs the build runs itself.
FROM zendia-jammy
RUN sed -i 's/^deb http/deb [arch=amd64] http/' /etc/apt/sources.list \
 && sed -i 's/^deb \[signed-by/deb [arch=amd64 signed-by/' /etc/apt/sources.list.d/*.list \
 && dpkg --add-architecture arm64 \
 && for s in jammy jammy-updates jammy-security; do echo "deb [arch=arm64] http://ports.ubuntu.com/ubuntu-ports $s main universe"; done \
    > /etc/apt/sources.list.d/arm64.list \
 && apt-get update && apt-get install -y --no-install-recommends qemu-user-static binutils-aarch64-linux-gnu \
    $(printf '%s:arm64 ' libc6-dev libstdc++-12-dev libatomic1 \
      libvulkan-dev libasound2-dev libdbus-1-dev libdrm-dev libegl1-mesa-dev libfontconfig-dev libfreetype-dev libgbm-dev \
      libgl1-mesa-dev libncurses-dev libpipewire-0.3-dev libpulse-dev libudev-dev libwayland-dev \
      libx11-dev libx11-xcb-dev libxcb1-dev libxcb-icccm4-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
      libxcursor-dev libxext-dev libxi-dev libxkbcommon-dev libxkbcommon-x11-dev libxrandr-dev libxrender-dev \
      libxtst-dev libxdamage-dev libxcomposite-dev libxfixes-dev) \
 && apt-get clean && rm -rf /var/lib/apt/lists/*
# The same tools for ARM under their usual names: a compiler for every build system, and what packaging looks into files
# with. `ldd` asks ARM's own loader.
RUN mkdir -p /usr/local/arm64/bin && cd /usr/local/arm64 \
 && printf '#!/bin/sh\nexec clang-22 --target=aarch64-linux-gnu "$@"\n' > clang \
 && printf '#!/bin/sh\nexec clang++-22 --target=aarch64-linux-gnu "$@"\n' > clang++ \
 && printf '#!/bin/sh\nexec qemu-aarch64-static /lib/ld-linux-aarch64.so.1 --list "$@"\n' > bin/ldd \
 && ln -s /usr/bin/aarch64-linux-gnu-strip bin/strip && ln -s /usr/bin/aarch64-linux-gnu-objdump bin/objdump \
 && chmod +x clang clang++ bin/ldd
