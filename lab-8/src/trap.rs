use crate::{arch, plic, timer, uart};

const SCAUSE_INTERRUPT: usize = 1usize << (usize::BITS - 1);
const S_SOFTWARE: usize = 1;
const S_EXTERNAL: usize = 9;

unsafe extern "C" {
    fn kernel_vector();
}

/// Point this hart at the kernel trap entry. Called when leaving U-mode for the
/// kernel and again before the scheduler re-enables interrupts.
pub fn set_kernel_entry() {
    unsafe {
        arch::set_stvec(kernel_vector as *const () as usize);
    }
}

#[repr(C)]
pub struct KernelTrapContext {
    pub x: [usize; 32],
}

pub fn context_layout_ok() -> bool {
    core::mem::size_of::<KernelTrapContext>() == 32 * core::mem::size_of::<usize>()
}

pub fn init_global() {
    plic::init();
}

pub fn init_hart() {
    set_kernel_entry();
    plic::init_hart(arch::hart_id());
    // 总开关必须是最后一步：入口和 PLIC 都就绪后才允许中断到达。
    arch::enable_supervisor_trap_interrupts();
}

#[no_mangle]
extern "C" fn kernel_trap_handler(context: &mut KernelTrapContext) {
    let _ = context;
    let scause = arch::read_scause();
    let is_interrupt = scause & SCAUSE_INTERRUPT != 0;
    let code = scause & !SCAUSE_INTERRUPT;

    if is_interrupt {
        if code == S_SOFTWARE {
            timer::update(arch::hart_id());
            return;
        }
        if code == S_EXTERNAL {
            handle_external_interrupt();
            return;
        }
    }

    report_unknown_trap(scause);
}

fn handle_external_interrupt() {
    let irq = plic::claim();
    if irq == plic::UART_IRQ {
        uart::handle_interrupt();
    } else if irq == plic::VIRTIO_IRQ {
        crate::virtio::interrupt();
    } else if irq != 0 {
        println!("lab-3 unknown external interrupt: irq={}", irq);
    }

    // 每个非零 claim 必须在同 context 恰好 complete 一次。
    if irq != 0 {
        plic::complete(irq);
    }
}

fn report_unknown_trap(scause: usize) -> ! {
    println!(
        "lab-3 unknown trap: scause={:#x} sepc={:#x} stval={:#x}",
        scause,
        arch::read_sepc(),
        arch::read_stval()
    );
    loop {
        arch::wait_for_interrupt();
    }
}
