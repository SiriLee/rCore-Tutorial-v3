//! User-mode trap entry/return and dispatch.

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::{arch, plic, process, syscall, timer, uart, user_vm};

const SCAUSE_INTERRUPT: usize = 1usize << (usize::BITS - 1);
const EXC_USER_ECALL: usize = 8;
const EXC_LOAD_PAGE_FAULT: usize = 13;
const EXC_STORE_PAGE_FAULT: usize = 15;
const INT_S_SUPERVISOR_SOFTWARE: usize = 1;
const INT_S_SUPERVISOR_EXTERNAL: usize = 9;

const SSTATUS_SPP: usize = 1 << 8;
const SSTATUS_SPIE: usize = 1 << 5;
const SSTATUS_SIE: usize = 1 << 1;

const USER_TIMER_TARGET: usize = 3;

static USER_TICKS: AtomicUsize = AtomicUsize::new(0);

#[repr(C)]
pub struct UserTrapContext {
    pub x: [usize; 32],
    pub sstatus: usize,
    pub sepc: usize,
    pub kernel_satp: usize,
    pub kernel_sp: usize,
    pub trap_handler: usize,
}

const _: () = assert!(
    core::mem::size_of::<UserTrapContext>() == 37 * core::mem::size_of::<usize>(),
    "UserTrapContext must hold 32 registers and five return fields"
);
const _: () = assert!(core::mem::offset_of!(UserTrapContext, sstatus) == 32 * 8);
const _: () = assert!(core::mem::offset_of!(UserTrapContext, sepc) == 33 * 8);
const _: () = assert!(core::mem::offset_of!(UserTrapContext, kernel_satp) == 34 * 8);
const _: () = assert!(core::mem::offset_of!(UserTrapContext, kernel_sp) == 35 * 8);
const _: () = assert!(core::mem::offset_of!(UserTrapContext, trap_handler) == 36 * 8);

impl UserTrapContext {
    pub fn app_init_context(
        entry: usize,
        user_sp: usize,
        kernel_satp: usize,
        kernel_sp: usize,
        trap_handler: usize,
    ) -> Self {
        let mut sstatus = arch::read_sstatus();
        sstatus &= !SSTATUS_SPP;
        sstatus |= SSTATUS_SPIE;
        sstatus &= !SSTATUS_SIE;

        let mut context = Self {
            x: [0; 32],
            sstatus,
            sepc: entry,
            kernel_satp,
            kernel_sp,
            trap_handler,
        };
        context.x[2] = user_sp;
        context
    }
}

pub fn layout_ok() -> bool {
    core::mem::size_of::<UserTrapContext>() == 37 * core::mem::size_of::<usize>()
        && core::mem::offset_of!(UserTrapContext, sstatus) == 32 * 8
        && core::mem::offset_of!(UserTrapContext, sepc) == 33 * 8
        && core::mem::offset_of!(UserTrapContext, kernel_satp) == 34 * 8
        && core::mem::offset_of!(UserTrapContext, kernel_sp) == 35 * 8
        && core::mem::offset_of!(UserTrapContext, trap_handler) == 36 * 8
}

/// Point this hart's `stvec` at the trampoline with S-mode interrupts masked.
/// The first `sret` restores `SIE` from the saved `SPIE` bit.
pub fn init() {
    arch::disable_interrupts();
    unsafe {
        arch::set_stvec(process::TRAMPOLINE);
    }
}

#[no_mangle]
pub extern "C" fn user_trap_handler(context: &mut UserTrapContext) -> ! {
    let scause = arch::read_scause();
    let is_interrupt = scause & SCAUSE_INTERRUPT != 0;
    let code = scause & !SCAUSE_INTERRUPT;

    if !is_interrupt && code == EXC_USER_ECALL {
        // Advance past `ecall` before looking at the syscall number, so the
        // same ecall cannot execute twice after `sret`.
        context.sepc = context.sepc.wrapping_add(4);
        context.x[10] = syscall::dispatch(context) as usize;
        trap_return();
    }

    if !is_interrupt && (code == EXC_LOAD_PAGE_FAULT || code == EXC_STORE_PAGE_FAULT) {
        let fault = arch::read_stval();
        match user_vm::grow_stack(fault) {
            Ok(()) => {
                syscall::report_stack_growth();
                trap_return();
            }
            Err(error) => {
                println!(
                    "lab-5 invalid stack fault: {} scause={:#x} sepc={:#x} stval={:#x}",
                    error, scause, context.sepc, fault
                );
                loop {
                    arch::wait_for_interrupt();
                }
            }
        }
    }

    if is_interrupt && code == INT_S_SUPERVISOR_SOFTWARE {
        timer::update(arch::hart_id());
        let ticks = USER_TICKS.fetch_add(1, Ordering::AcqRel) + 1;
        if ticks == USER_TIMER_TARGET {
            println!("lab-5 user timer: PASS");
        }
        trap_return();
    }

    if is_interrupt && code == INT_S_SUPERVISOR_EXTERNAL {
        let irq = plic::claim();
        if irq == plic::UART_IRQ {
            uart::handle_interrupt_user();
        } else if irq != 0 {
            println!("lab-5 unknown external interrupt: irq={}", irq);
        }
        if irq != 0 {
            plic::complete(irq);
        }
        trap_return();
    }

    println!(
        "lab-5 unknown trap: scause={:#x} sepc={:#x} stval={:#x}",
        scause,
        arch::read_sepc(),
        arch::read_stval()
    );
    loop {
        arch::wait_for_interrupt();
    }
}

unsafe extern "C" {
    fn user_vector();
    fn user_restore();
}

/// Return to U-mode from the kernel stack.
///
/// `a0` is the user virtual address of the trap frame and `a1` the user page
/// table token. The jump target is `user_restore` relocated into the
/// trampoline page, because both page tables map that page.
pub fn trap_return() -> ! {
    let user_token = process::current().token();
    let restore_va = process::TRAMPOLINE
        + (user_restore as *const () as usize - user_vector as *const () as usize);

    unsafe {
        arch::set_stvec(process::TRAMPOLINE);
        core::arch::asm!(
            "fence.i",
            "jr {restore}",
            restore = in(reg) restore_va,
            in("a0") process::TRAP_CONTEXT,
            in("a1") user_token,
            options(noreturn)
        );
    }
}
