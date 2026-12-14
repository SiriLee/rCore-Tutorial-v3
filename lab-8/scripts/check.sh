#!/bin/sh
set -eu

kernel=${1:-kernel-qemu.elf}
qemu=${QEMU:-qemu-system-riscv64}
objdump=${OBJDUMP:-rust-objdump}
qemu_log=$(mktemp -t lab8-qemu.XXXXXX)
asm_log=$(mktemp -t lab8-asm.XXXXXX)
qemu_pid=

cleanup() {
    if [ -n "$qemu_pid" ] && kill -0 "$qemu_pid" 2>/dev/null; then
        kill "$qemu_pid" 2>/dev/null || true
        wait "$qemu_pid" 2>/dev/null || true
    fi
    rm -f "$qemu_log" "$asm_log"
}
trap cleanup EXIT INT TERM

fail_with_log() {
    echo "$1" >&2
    echo 'QEMU output:' >&2
    sed -n '1,260p' "$qemu_log" >&2
    exit 1
}

require_output() {
    grep -F "$1" "$qemu_log" >/dev/null 2>&1 \
        || fail_with_log "missing expected output: $1"
}

"$objdump" -d "$kernel" >"$asm_log"
grep -F '<__switch>:' "$asm_log" >/dev/null \
    || fail_with_log 'missing __switch'
grep -F '<user_vector>:' "$asm_log" >/dev/null \
    || fail_with_log 'missing user_vector'
grep -F '<user_restore>:' "$asm_log" >/dev/null \
    || fail_with_log 'missing user_restore'
grep -E '[[:space:]]sret([[:space:]]|$)' "$asm_log" >/dev/null \
    || fail_with_log 'missing sret'

start_qemu() {
    : >"$qemu_log"
    "$qemu" -machine virt -bios none -kernel "$kernel" -m 128M -smp 2 \
        -nographic -global virtio-mmio.force-legacy=true \
        -drive file=disk.img,if=none,format=raw,id=x0 \
        -device virtio-blk-device,drive=x0,bus=virtio-mmio-bus.0 >"$qemu_log" 2>&1 &
    qemu_pid=$!
}

wait_for_output() {
    attempt=0
    while [ "$attempt" -lt 450 ]; do
        if grep -F "$1" "$qemu_log" >/dev/null 2>&1; then
            return 0
        fi
        if ! kill -0 "$qemu_pid" 2>/dev/null; then
            fail_with_log 'QEMU exited before Lab 8 completed'
        fi
        attempt=$((attempt + 1))
        sleep 0.1
    done
    fail_with_log "timed out waiting for: $1"
}

stop_qemu() {
    kill "$qemu_pid" 2>/dev/null || true
    wait "$qemu_pid" 2>/dev/null || true
    qemu_pid=
}

start_qemu
wait_for_output 'lab-8 flush readback test: PASS'

for output in \
    'lab-6 process-table test: PASS' \
    'lab-6 scheduler test: PASS' \
    'lab-6 preemption test: PASS' \
    'lab-6 fork test: PASS' \
    'lab-6 wait-exit test: PASS' \
    'lab-6 sleep-wakeup test: PASS' \
    'lab-6 sleeplock test: PASS' \
    'lab-6 syscall test: PASS' \
    'lab-7 layout:' \
    'lab-7 bitmap test: PASS' \
    'lab-7 virtio irq test: PASS' \
    'lab-7 buffer read-write test: PASS' \
    'lab-7 bitmap allocation test: PASS' \
    'lab-7 persistent read-write test: PASS' \
    'lab-7 buffer cache test: PASS' \
    'lab-7 user syscall test: PASS' \
    'lab-8 mkfs root test: PASS' \
    'lab-8 inode lifecycle test: PASS' \
    'lab-8 block reclaim test: PASS' \
    'lab-8 direct-indirect test: PASS' \
    'lab-8 directory test: PASS' \
    'lab-8 absolute path test: PASS' \
    'lab-8 flush readback test: PASS'; do
    require_output "$output"
done

if grep -E 'KERNEL PANIC|lab-[678] user test: FAIL|lab-8 test: FAIL' "$qemu_log" >/dev/null 2>&1; then
    fail_with_log 'kernel panic or user test failure'
fi

disk_bytes=$(wc -c < disk.img | tr -d '[:space:]')
[ "$disk_bytes" -eq 33632256 ] || fail_with_log "unexpected disk image size: $disk_bytes"

sed -n '1,260p' "$qemu_log"
stop_qemu

# Boot again with the same image. The second run must read files written in run 1.
start_qemu
wait_for_output 'lab-8 reboot persistence test: PASS'
require_output 'lab-6 syscall test: PASS'
require_output 'lab-7 user syscall test: PASS'
require_output 'lab-8 mkfs root test: PASS'
if grep -E 'KERNEL PANIC|lab-[678] user test: FAIL|lab-8 test: FAIL' "$qemu_log" >/dev/null 2>&1; then
    fail_with_log 'kernel panic or user test failure on reboot'
fi
sed -n '1,260p' "$qemu_log"
echo 'lab-8 check: PASS'
