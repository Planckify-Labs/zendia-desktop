#!/usr/bin/env bash
# Builds the engine's third-party libraries for Windows. Its trees are its own, so a Linux build is never disturbed.
set -euo pipefail
. "$(dirname "$0")/arch.sh"; . "$WC/env.sh"
export VCPKG_MAX_CONCURRENCY="${JOBS:-12}"
mkdir -p "$SHARED/vcpkg/downloads"
"$VCPKG_ROOT/vcpkg" install --x-manifest-root="$WC/manifest" --x-install-root="$WC/vcpkg_installed" \
  --x-buildtrees-root="$WC/vcpkg/buildtrees" --x-packages-root="$WC/vcpkg/packages" --downloads-root="$SHARED/vcpkg/downloads" \
  --overlay-ports="$WC/overlay-ports" --overlay-ports="$ROOT/Meta/CMake/vcpkg/overlay-ports" \
  --overlay-triplets="$WC/triplets" --overlay-triplets="$ROOT/Meta/CMake/vcpkg/release-triplets" \
  --triplet="$TRIPLET" --host-triplet=x64-linux-dynamic --allow-unsupported --clean-after-build --disable-metrics "$@"

# FFmpeg says nothing when it leaves out an encoder that it can't link. Without these there is no sound in a recording or a
# call, and no picture.
for encoder in 'libopus Opus' 'libvpx VP8'; do
  grep -qa "$encoder" "$WC/vcpkg_installed/$TRIPLET/bin/"avcodec-ladybird-*.dll || { echo "FFmpeg was built without $encoder" >&2; exit 1; }
done
