# Sourced by the scripts next to it: which processor they build for. ARCH=x86_64 is the default, ARCH=aarch64 is Windows
# on ARM. Each has trees of its own; downloads and finished libraries are kept in one place for both. ENGINE_DIR puts the
# engine's build, the largest of them, somewhere else, such as on a drive with more room.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
SHARED="$ROOT/Build/win-cross"
ARCH="${ARCH:-x86_64}"
case "$ARCH" in
  x86_64) WC="$SHARED"; B="$ROOT/Build/release-windows"; VC_ARCH=x64; PROCESSOR=AMD64 ;;
  aarch64) WC="$ROOT/Build/win-cross-arm64"; B="$ROOT/Build/release-windows-arm64"; VC_ARCH=arm64; PROCESSOR=ARM64 ;;
  *) echo "ARCH is x86_64 or aarch64, not $ARCH" >&2; exit 2 ;;
esac
B="${ENGINE_DIR:-$B}"
TARGET="$ARCH-pc-windows-msvc"; TARGET_ENV="${TARGET//-/_}"; TRIPLET="$VC_ARCH-windows"
