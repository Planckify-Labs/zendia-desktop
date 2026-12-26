#!/usr/bin/env bash
# Builds the engine's third-party libraries for Windows. Its trees are its own, so a Linux build is never disturbed.
set -euo pipefail
. "$(dirname "$0")/arch.sh"; . "$WC/env.sh"
export VCPKG_MAX_CONCURRENCY="${JOBS:-12}"
mkdir -p "$SHARED/vcpkg/downloads"
exec "$VCPKG_ROOT/vcpkg" install --x-manifest-root="$WC/manifest" --x-install-root="$WC/vcpkg_installed" \
  --x-buildtrees-root="$WC/vcpkg/buildtrees" --x-packages-root="$WC/vcpkg/packages" --downloads-root="$SHARED/vcpkg/downloads" \
  --overlay-ports="$WC/overlay-ports" --overlay-ports="$ROOT/Meta/CMake/vcpkg/overlay-ports" \
  --overlay-triplets="$WC/triplets" --overlay-triplets="$ROOT/Meta/CMake/vcpkg/release-triplets" \
  --triplet="$TRIPLET" --host-triplet=x64-linux-dynamic --allow-unsupported --clean-after-build --disable-metrics "$@"
