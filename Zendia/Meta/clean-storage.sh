#!/usr/bin/env bash
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

# Safely removes reproducible build intermediates, caches, and temporary QA outputs
# from the repository. Source files, uncommitted edits, .git, and active runtime
# binaries are preserved by default.

set -euo pipefail
shopt -s nullglob

usage() {
    cat <<'EOF'
Usage: Zendia/Meta/clean-storage.sh [OPTIONS]

Safely delete reproducible build artifacts, caches, and temporary QA outputs.

Default mode removes:
  - Zendia/target/{debug,x86_64-pc-windows-msvc,tmp}
  - Zendia/target/release intermediate dirs/files (deps, build, examples,
    incremental, .fingerprint, *.rlib, *.d) while keeping release binaries
  - Build/{release/cargo,release/vcpkg-deps,release/Tests,release-windows,win-cross}
  - Build/{caches,vcpkg-release/{buildtrees,packages,downloads},dist/Zendia}
  - .rport/{logs,qa-harness/{bin,home-*,shots,*.log,__pycache__}}
  - Repository __pycache__ directories (excluding .git and Build/venv)

Options:
  -n, --dry-run   Show what would be deleted and its size without deleting
  -y, --yes       Skip interactive confirmation prompt
      --dist      Also remove packaged installers/archives in Build/dist
      --all       Deep clean: remove entire Build/ and Zendia/target/ directories
      --deep      Alias for --all
      --force     Proceed even if active build or browser processes are detected
  -h, --help      Show this help message and exit
EOF
}

DRY_RUN=false
YES=false
INCLUDE_DIST=false
DEEP=false
FORCE=false

while [[ $# -gt 0 ]]; do
    case "$1" in
        -n|--dry-run)
            DRY_RUN=true
            shift
            ;;
        -y|--yes)
            YES=true
            shift
            ;;
        --dist)
            INCLUDE_DIST=true
            shift
            ;;
        --all|--deep)
            DEEP=true
            shift
            ;;
        --force)
            FORCE=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Error: unknown option '$1'." >&2
            usage >&2
            exit 2
            ;;
    esac
done

REPO_ROOT="$(git rev-parse --show-toplevel)"
if [[ -z "$REPO_ROOT" || "$REPO_ROOT" == "/" || ! -d "$REPO_ROOT/Zendia" ]]; then
    echo "Error: could not locate repository root (got '$REPO_ROOT')." >&2
    exit 1
fi
cd "$REPO_ROOT"

declare -a BUILD_PROCS=()
declare -a RUNTIME_PROCS=()

detect_active_processes() {
    local proc_dir pid comm cwd cmdline exe
    for proc_dir in /proc/[0-9]*; do
        [[ -d "$proc_dir" ]] || continue
        pid="${proc_dir##*/}"

        comm=""
        IFS= read -r comm < "$proc_dir/comm" 2>/dev/null || continue
        case "$comm" in
            cargo|rustc|cmake|ninja|cc1plus|clang|clang++|lld|ld.lld)
                cwd="$(readlink "$proc_dir/cwd" 2>/dev/null || true)"
                cmdline="$(tr '\0' ' ' < "$proc_dir/cmdline" 2>/dev/null || true)"
                if [[ "$cwd" == "$REPO_ROOT" || "$cwd" == "$REPO_ROOT/"* || "$cmdline" == *"$REPO_ROOT"* ]]; then
                    BUILD_PROCS+=("$pid ($comm)")
                fi
                ;;
        esac

        exe="$(readlink "$proc_dir/exe" 2>/dev/null || true)"
        if [[ "$exe" == "$REPO_ROOT/Build/release/"* || "$exe" == "$REPO_ROOT/Zendia/target/release/"* ]]; then
            RUNTIME_PROCS+=("$pid ($comm: ${exe#"$REPO_ROOT"/})")
        fi
    done
}

detect_active_processes

if (( ${#BUILD_PROCS[@]} > 0 )); then
    echo "Active build processes detected in $REPO_ROOT:" >&2
    printf '  %s\n' "${BUILD_PROCS[@]}" >&2
    if ! $DRY_RUN && ! $FORCE; then
        echo "Error: aborting while build processes are active (use --force to override)." >&2
        exit 1
    else
        echo "Warning: active build processes detected." >&2
    fi
fi

if (( ${#RUNTIME_PROCS[@]} > 0 )); then
    if $DEEP; then
        echo "Active browser/runtime processes detected using Build/release or Zendia/target/release:" >&2
        printf '  %s\n' "${RUNTIME_PROCS[@]}" >&2
        if ! $DRY_RUN && ! $FORCE; then
            echo "Error: refusing --all/--deep while runtime processes are running (close them or pass --force)." >&2
            exit 1
        else
            echo "Warning: --all/--deep would remove binaries/libraries currently in use." >&2
        fi
    else
        echo "Note: ${#RUNTIME_PROCS[@]} active process(es) using Build/release or Zendia/target/release; runtime files will be preserved."
    fi
fi

declare -a TARGETS=()
declare -A SEEN_TARGETS=()

add_if_exists() {
    local rel="$1"
    rel="${rel#./}"
    if [[ -z "$rel" || "$rel" == "." || "$rel" == ".." || "$rel" == /* || "$rel" == *"/../"* || "$rel" == "../"* || "$rel" == *"/.." ]]; then
        echo "Error: refusing unsafe target path '$rel'." >&2
        exit 1
    fi
    if [[ -e "$rel" || -L "$rel" ]]; then
        if [[ -z "${SEEN_TARGETS[$rel]+x}" ]]; then
            SEEN_TARGETS["$rel"]=1
            TARGETS+=("$rel")
        fi
    fi
}

if $DEEP; then
    add_if_exists "Build"
    add_if_exists "Zendia/target"
else
    add_if_exists "Zendia/target/debug"
    add_if_exists "Zendia/target/x86_64-pc-windows-msvc"
    add_if_exists "Zendia/target/tmp"
    add_if_exists "Zendia/target/release/deps"
    add_if_exists "Zendia/target/release/build"
    add_if_exists "Zendia/target/release/examples"
    add_if_exists "Zendia/target/release/incremental"
    add_if_exists "Zendia/target/release/.fingerprint"
    for p in Zendia/target/release/*.rlib Zendia/target/release/*.d; do
        add_if_exists "$p"
    done

    add_if_exists "Build/release/cargo"
    add_if_exists "Build/release/vcpkg-deps"
    add_if_exists "Build/release/Tests"
    add_if_exists "Build/release-windows"
    add_if_exists "Build/win-cross"

    add_if_exists "Build/vcpkg-release/buildtrees"
    add_if_exists "Build/vcpkg-release/packages"
    add_if_exists "Build/vcpkg-release/downloads"
    add_if_exists "Build/caches"
    add_if_exists "Build/dist/Zendia"

    if $INCLUDE_DIST; then
        for p in \
            Build/dist/*.tar.gz \
            Build/dist/*.tar.gz.sha256 \
            Build/dist/*.msi \
            Build/dist/*.msi.sha256 \
            Build/dist/*.AppImage \
            Build/dist/*.AppImage.sha256; do
            add_if_exists "$p"
        done
    fi
fi

add_if_exists ".rport/qa-harness/bin"
for p in .rport/qa-harness/home-*; do
    add_if_exists "$p"
done
add_if_exists ".rport/qa-harness/shots"
for p in .rport/qa-harness/*.log; do
    add_if_exists "$p"
done
add_if_exists ".rport/qa-harness/__pycache__"
add_if_exists ".rport/logs"

if $DEEP; then
    while IFS= read -r -d '' pycache; do
        add_if_exists "$pycache"
    done < <(find . \
        \( -path './.git' -o -path './Build' -o -path './Zendia/target' \) -prune \
        -o -type d -name '__pycache__' -prune -print0)
else
    while IFS= read -r -d '' pycache; do
        add_if_exists "$pycache"
    done < <(find . \
        \( -path './.git' -o -path './Build/venv' \) -prune \
        -o -type d -name '__pycache__' -prune -print0)
fi

if (( ${#TARGETS[@]} == 0 )); then
    echo "Nothing to clean."
    df -h .
    exit 0
fi

echo "Reproducible targets queued for deletion (${#TARGETS[@]}):"
du -sh -- "${TARGETS[@]}"
total_line="$(du -shc -- "${TARGETS[@]}" | tail -n 1)"
echo "Total reclaimable: ${total_line%%$'\t'*}"

if $DRY_RUN; then
    echo "Dry run: no files were deleted."
    exit 0
fi

if ! $YES; then
    if [[ ! -t 0 ]]; then
        echo "Error: stdin is not a TTY; pass --yes to confirm deletion (or --dry-run to preview)." >&2
        exit 1
    fi
    read -r -p "Delete these reproducible files? [y/N] " reply
    if [[ ! "$reply" =~ ^[Yy]([Ee][Ss])?$ ]]; then
        echo "Aborted."
        exit 0
    fi
fi

echo "Disk usage before:"
df -h .

rm -rf -- "${TARGETS[@]}"

echo "Disk usage after:"
df -h .
