#!/usr/bin/env bash
# Build rCore, inject the Linux programs into the easy-fs image, and repack it.
#
# easy-fs-fuse enumerates *.rs names in the source dir and reads the matching
# binary from the target dir. A program is therefore staged by placing a
# same-named .rs placeholder next to its binary. Staging happens under
# project/build/ so the upstream user/ directory is never modified.
set -euo pipefail

cd "$(dirname "$0")/../.."
PROJECT=project
TARGET=riscv64gc-unknown-none-elf
USER_BIN="user/target/$TARGET/release"
STAGE="$PROJECT/build/fs-stage"

make -C os build

rm -rf "$STAGE"
mkdir -p "$STAGE/src" "$STAGE/bin"
: > "$STAGE/bin/.linux-abi"

cp user/src/bin/*.rs "$STAGE/src/"
find "$USER_BIN" -maxdepth 1 -type f ! -name fs.img -exec cp {} "$STAGE/bin/" \;

stage_program() {
    local name="$1" src="$2"
    [ -f "$src" ] || { echo "missing $src" >&2; exit 1; }
    cp "$src" "$STAGE/bin/$name"
    : > "$STAGE/src/$name.rs"
    echo "staged: $name"
}

stage_linux_program() {
    local name="$1" src="$2"
    stage_program "$name" "$src"
    printf '%s\n' "$name" >> "$STAGE/bin/.linux-abi"
}

stage_linux_program min_raw  "$PROJECT/build/min_raw"
stage_linux_program min_eno  "$PROJECT/build/min_eno"
stage_linux_program min_file "$PROJECT/build/min_file"
stage_linux_program min_proc "$PROJECT/build/min_proc"
stage_linux_program min_std  "$PROJECT/build/min_std"

# Optional third-party programs (fetched manually, see third_party/README.md).
if [ -f "$PROJECT/third_party/bin/busybox" ]; then
    stage_linux_program busybox "$PROJECT/third_party/bin/busybox"
fi

# The manifest is a hidden easy-fs file, so `ls` without `-a` does not show it.
: > "$STAGE/src/.linux-abi.rs"

(cd easy-fs-fuse && cargo run --release -- -s "../$STAGE/src/" -t "../$STAGE/bin/")
cp "$STAGE/bin/fs.img" "$USER_BIN/fs.img"
echo "fs image ready: $USER_BIN/fs.img"
