KERNEL := target/riscv64gc-unknown-none-elf/release/lab1-rcore
USER_ELF := user/target/riscv64gc-unknown-none-elf/release/lab6-user
QEMU ?= qemu-system-riscv64
OBJDUMP ?= rust-objdump

.PHONY: all user build disk qemu disasm check clean
all: build
user:
	cd user && RUSTFLAGS="-Clink-arg=-Tlinker.ld -Crelocation-model=static" cargo build --release
build: user
	cargo build --release
	cp $(KERNEL) kernel-qemu.elf
disk:
	mkdir -p target/host
	rustc --edition=2021 -O tools/mkfs.rs -o target/host/mkfs
	target/host/mkfs disk.img
qemu: build disk
	$(QEMU) -machine virt -bios none -kernel kernel-qemu.elf -m 128M -smp 2 -nographic -global virtio-mmio.force-legacy=true -drive file=disk.img,if=none,format=raw,id=x0 -device virtio-blk-device,drive=x0,bus=virtio-mmio-bus.0
disasm: build
	$(OBJDUMP) -d kernel-qemu.elf > kernel.asm
check: build disk
	QEMU="$(QEMU)" OBJDUMP="$(OBJDUMP)" ./scripts/check.sh kernel-qemu.elf
clean:
	cargo clean
	cd user && cargo clean
	rm -f kernel-qemu.elf kernel.asm disk.img
