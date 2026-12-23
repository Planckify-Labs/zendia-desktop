#!/usr/bin/env bash
set -euo pipefail

HOST_PKGDATA="$1"
shift

ENTRY=""
TMPDIR="./out/tmp"
PKGNAME=""
REV=""
LIBNAME=""
SRCDIR=""
OUTDIR="../lib"
INSTALLDIR=""
LISTFILE=""

while [ $# -gt 0 ]; do
  case "$1" in
    -e) ENTRY="$2"; shift 2 ;;
    -T) TMPDIR="$2"; shift 2 ;;
    -p) PKGNAME="$2"; shift 2 ;;
    -r) REV="$2"; shift 2 ;;
    -L) LIBNAME="$2"; shift 2 ;;
    -s) SRCDIR="$2"; shift 2 ;;
    -d) OUTDIR="$2"; shift 2 ;;
    -I) INSTALLDIR="$2"; shift 2 ;;
    -O|-m|-C) shift 2 ;;
    -q|-c|-w|-v|-F|-f|-z|-u|-b) shift ;;
    -*) shift ;;
    *) LISTFILE="$1"; shift ;;
  esac
done

[ -n "$SRCDIR" ] || SRCDIR="./out/build/${PKGNAME}"
[ -n "$LIBNAME" ] || LIBNAME="$PKGNAME"
DLL_FILE="${OUTDIR}/${LIBNAME}${REV}.dll"
LIB_FILE="${OUTDIR}/${LIBNAME}.lib"

if [ -n "$INSTALLDIR" ]; then
  mkdir -p "$INSTALLDIR"
  install -c "$DLL_FILE" "$INSTALLDIR/"
  if [ -f "$LIB_FILE" ]; then
    install -c "$LIB_FILE" "$INSTALLDIR/"
  fi
  exit 0
fi

# Pack the filtered ICU data into a single .dat file using the host pkgdata tool.
"$HOST_PKGDATA" -q -c -m common -p "$PKGNAME" -T "$TMPDIR" -d "$TMPDIR" -s "$SRCDIR" "$LISTFILE"

DAT_FILE="${TMPDIR}/${PKGNAME}.dat"
ASM_FILE="${TMPDIR}/${PKGNAME}_embed.S"
OBJ_FILE="${TMPDIR}/${PKGNAME}_embed.obj"
RES_FILE="${TMPDIR}/icudata.res"

cat > "$ASM_FILE" <<EOF
.section .rdata,"dr"
.globl ${ENTRY}_dat
.p2align 4
${ENTRY}_dat:
.incbin "${DAT_FILE}"
EOF

/usr/bin/clang --target=x86_64-pc-windows-msvc -c "$ASM_FILE" -o "$OBJ_FILE"

LINK_INPUTS=("$OBJ_FILE")
if [ -f "$RES_FILE" ]; then
  LINK_INPUTS+=("$RES_FILE")
fi

mkdir -p "$OUTDIR"
lld-link /DLL /NOENTRY /MACHINE:X64 /NOLOGO \
  "/EXPORT:${ENTRY}_dat,DATA" \
  "/IMPLIB:${LIB_FILE}" \
  "/OUT:${DLL_FILE}" \
  "${LINK_INPUTS[@]}"
