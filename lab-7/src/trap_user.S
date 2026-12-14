    .section .text.trampoline
    .align 12

# 0x7fffe000 must match `process::TRAP_CONTEXT` (TRAMPOLINE - PAGE_SIZE).

    .globl user_vector
    .globl user_restore

# On entry from U-mode:
#   sp       = user stack pointer
#   sscratch = TRAP_CONTEXT (set by user_restore before sret)
# After the swap:
#   sp       = TRAP_CONTEXT
#   sscratch = user stack pointer
user_vector:
    csrrw sp, sscratch, sp

    # Save x1, x3..x31. x2 is recovered from sscratch, x0 is constant zero.
    sd x1,     8(sp)
    sd x3,    24(sp)
    sd x4,    32(sp)
    sd x5,    40(sp)
    sd x6,    48(sp)
    sd x7,    56(sp)
    sd x8,    64(sp)
    sd x9,    72(sp)
    sd x10,   80(sp)
    sd x11,   88(sp)
    sd x12,   96(sp)
    sd x13,  104(sp)
    sd x14,  112(sp)
    sd x15,  120(sp)
    sd x16,  128(sp)
    sd x17,  136(sp)
    sd x18,  144(sp)
    sd x19,  152(sp)
    sd x20,  160(sp)
    sd x21,  168(sp)
    sd x22,  176(sp)
    sd x23,  184(sp)
    sd x24,  192(sp)
    sd x25,  200(sp)
    sd x26,  208(sp)
    sd x27,  216(sp)
    sd x28,  224(sp)
    sd x29,  232(sp)
    sd x30,  240(sp)
    sd x31,  248(sp)

    # Save the user stack pointer that the swap parked in sscratch.
    csrr t0, sscratch
    sd t0,    16(sp)
    csrr t0, sstatus
    sd t0,   256(sp)
    csrr t0, sepc
    sd t0,   264(sp)

    # Switch to the kernel page table and the process kernel stack. The
    # kernel page table maps TRAP_CONTEXT to the same frame, so the Rust
    # handler can keep using the fixed virtual address after `satp` changes.
    ld t0,   272(sp)        # kernel_satp
    ld t1,   288(sp)        # trap_handler
    ld t2,   296(sp)        # kernel_tp (hart id)
    ld sp,   280(sp)        # kernel_sp
    csrw satp, t0
    sfence.vma
    mv tp, t2

    # The Rust handler locates the current trap frame from the process slot,
    # so no fixed kernel virtual address is required here.
    jr t1

user_restore:
    # a0 = TRAP_CONTEXT, a1 = user page table token
    csrw satp, a1
    sfence.vma
    csrw sscratch, a0
    mv sp, a0

    ld t0,   256(sp)
    ld t1,   264(sp)
    csrw sstatus, t0
    csrw sepc, t1

    ld x1,     8(sp)
    ld x3,    24(sp)
    ld x4,    32(sp)
    ld x5,    40(sp)
    ld x6,    48(sp)
    ld x7,    56(sp)
    ld x8,    64(sp)
    ld x9,    72(sp)
    ld x10,   80(sp)
    ld x11,   88(sp)
    ld x12,   96(sp)
    ld x13,  104(sp)
    ld x14,  112(sp)
    ld x15,  120(sp)
    ld x16,  128(sp)
    ld x17,  136(sp)
    ld x18,  144(sp)
    ld x19,  152(sp)
    ld x20,  160(sp)
    ld x21,  168(sp)
    ld x22,  176(sp)
    ld x23,  184(sp)
    ld x24,  192(sp)
    ld x25,  200(sp)
    ld x26,  208(sp)
    ld x27,  216(sp)
    ld x28,  224(sp)
    ld x29,  232(sp)
    ld x30,  240(sp)
    ld x31,  248(sp)

    ld sp,    16(sp)
    sret
