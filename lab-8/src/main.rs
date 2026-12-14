#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, Ordering};

static STARTED: AtomicBool = AtomicBool::new(false);
static TRAPS_READY: AtomicBool = AtomicBool::new(false);
static INIT_READY: AtomicBool = AtomicBool::new(false);

mod arch;
#[macro_use]
mod console;
mod disk_syscall;
mod lab8_test;
mod mm;
mod mmap;
mod plic;
mod process;
mod process_table;
mod scheduler;
mod sleep_lock;
mod sync;
mod syscall;
mod task_context;
mod test_state;
mod timer;
mod trap;
mod trap_user;
mod uart;
mod user_access;
mod user_image;
mod user_vm;
mod virtio;

core::arch::global_asm!(include_str!("entry.S"));
core::arch::global_asm!(include_str!("trap.S"));
core::arch::global_asm!(include_str!("trap_user.S"));
core::arch::global_asm!(include_str!("switch.S"));

fn halt() -> ! {
    loop {
        arch::wait_for_interrupt();
    }
}

#[no_mangle]
extern "C" fn start(hart_id: usize) -> ! {
    let mut mstatus = arch::read_mstatus();
    mstatus &= !arch::MSTATUS_MPP_MASK;
    mstatus |= arch::MSTATUS_MPP_S;

    unsafe {
        arch::write_mstatus(mstatus);
        arch::write_mepc(rust_main as *const () as usize);
        arch::write_satp(0);
        arch::write_pmpaddr0(usize::MAX);
        arch::write_pmpcfg0(arch::PMP_R | arch::PMP_W | arch::PMP_X | arch::PMP_A_TOR);
        arch::write_tp(hart_id);
        // 把同步异常与 S-mode 软件/时钟/外部中断委托给 S-mode。
        arch::write_medeleg(0xffff);
        arch::write_mideleg((1 << 1) | (1 << 5) | (1 << 9));
        timer::init_machine(hart_id);
        asm!("mret", options(noreturn));
    }
}

fn create_root() -> Result<usize, &'static str> {
    let slot = process_table::alloc()?;
    let result = (|| -> Result<usize, &'static str> {
        let process = process::UserProcess::from_elf(user_image::USER_ELF, slot)?;
        if !process.layout_check() {
            return Err("root address-space check failed");
        }
        println!(
            "lab-6 root: slot={} entry={:#x} segments={}",
            slot, process.entry, process.segment_count
        );
        process_table::publish(slot, process, None);
        process_table::set_root(slot);
        Ok(slot)
    })();
    if result.is_err() {
        let _ = process_table::free(slot);
    }
    result
}

#[no_mangle]
extern "C" fn rust_main() -> ! {
    let hart_id = arch::hart_id();

    // 阶段一：UART 必须先就绪，之后任何 hart 才允许输出。
    if hart_id == 0 {
        uart::init();
        STARTED.store(true, Ordering::Release);
    } else {
        while !STARTED.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }

    // 阶段二：只有 hart 0 初始化页帧分配器并建立内核页表。
    if hart_id == 0 {
        extern "C" {
            fn ekernel();
        }

        unsafe {
            mm::frame_allocator_init(
                mm::PhysAddr(ekernel as *const () as usize),
                mm::PhysAddr(0x8800_0000),
            );
        }

        if !mm::run_tests() {
            println!("hart 0: memory self-test failed, paging left disabled");
            halt();
        }
    }

    // 阶段三：两个 hart 都 Acquire 等待 hart 0 发布的同一个 token。
    let token = loop {
        let token = mm::kernel_token();
        if token != 0 {
            break token;
        }
        core::hint::spin_loop();
    };
    unsafe { arch::activate_page_table(token) };
    println!("hart {} paging enabled", hart_id);

    // 阶段四：PLIC 三页已映射，才能初始化 PLIC 并打开 trap。
    if hart_id == 0 {
        trap::init_global();
        TRAPS_READY.store(true, Ordering::Release);
    } else {
        while !TRAPS_READY.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }
    trap::init_hart();
    if hart_id == 0 {
        uart::enable_receive_interrupt();
    }
    println!("hart {} traps enabled", hart_id);

    // The disk is probed only after paging, the MMIO mapping, PLIC and traps
    // are all live. The root process is published later, so the filesystem is
    // installed before any user can issue a disk system call.
    if hart_id == 0 {
        lab7_disk_test();
    }

    // Both harts must participate in the mmap node-pool barrier before either
    // enters the process table.
    mmap::pool_hart_test(hart_id);

    if hart_id == 0 {
        let context_ok = trap::context_layout_ok() && trap_user::layout_ok();
        println!(
            "lab-3 context test: {}",
            if context_ok { "PASS" } else { "FAIL" }
        );
        while timer::ticks() < 3 {
            arch::wait_for_interrupt();
        }
        println!("lab-3 timer test: PASS ticks={}", timer::ticks());
    }

    // 阶段五：进程表并发自检。Hart 1 在这里等待 hart 0 完成初始化。
    let table_ok = process_table::concurrency_test(hart_id);
    if hart_id == 0 && !table_ok {
        println!("lab-6 process-table: FAIL");
        halt();
    }

    if hart_id == 0 {
        if !process::elf_reject_test() {
            println!("lab-4 elf reject test: FAIL");
            halt();
        }
        println!("lab-4 elf reject test: PASS");

        match create_root() {
            Ok(_) => {}
            Err(error) => {
                println!("lab-6 root creation: FAIL: {}", error);
                halt();
            }
        }
        // All address spaces and the fixed table are ready; both harts may now
        // enter their own scheduler loop.
        INIT_READY.store(true, Ordering::Release);
    } else {
        while !INIT_READY.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }

    scheduler::scheduler()
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    loop {
        arch::wait_for_interrupt();
    }
}

/// Boot-time disk checks: real VirtIO reads, superblock validation, one
/// bitmap allocate/free round trip and a write/flush/reload cache test. The
/// filesystem is installed for user system calls only after every check
/// succeeds.
fn lab7_disk_test() {
    use lab7_disk::fs::FileSystem;

    let device = match virtio::VirtioBlock::init() {
        Ok(device) => device,
        Err(error) => {
            println!("lab-7 virtio init: FAIL: {:?}", error);
            halt();
        }
    };
    let mut fs = match FileSystem::open(device) {
        Ok(fs) => fs,
        Err(error) => {
            println!("lab-7 superblock: FAIL: {:?}", error);
            halt();
        }
    };

    let sb = fs.superblock();
    println!(
        "lab-7 layout: blocks={} inodes={} data_start={}",
        sb.total_blocks, sb.total_inodes, sb.data_firstblock
    );

    let inode = match fs.alloc_inode() {
        Ok(inode) => inode,
        Err(error) => {
            println!("lab-7 alloc inode: FAIL: {:?}", error);
            halt();
        }
    };
    let block = match fs.alloc_block() {
        Ok(block) => block,
        Err(error) => {
            println!("lab-7 alloc block: FAIL: {:?}", error);
            halt();
        }
    };
    if fs.free_inode(inode).is_err() || fs.free_block(block).is_err() {
        println!("lab-7 bitmap: FAIL: cannot release boot resources");
        halt();
    }
    println!("lab-7 bitmap test: PASS");

    // Use a block outside the freshly allocated bitmap slot so this test does
    // not change the user-visible allocation state.
    let handle = match fs.get_block(sb.data_firstblock + 500) {
        Ok(handle) => handle,
        Err(error) => {
            println!("lab-7 get block: FAIL: {:?}", error);
            halt();
        }
    };
    let data = match fs.block_data_mut(handle) {
        Ok(data) => data,
        Err(error) => {
            println!("lab-7 block data: FAIL: {:?}", error);
            halt();
        }
    };
    data[0] = 0x7a;
    if fs.write_block(handle).is_err() {
        println!("lab-7 write block: FAIL");
        halt();
    }
    if fs.put_block(handle).is_err() {
        println!("lab-7 put block: FAIL");
        halt();
    }

    // Drop the inactive page so the next read must come from the device, not
    // from the cached copy left by the write path.
    let _ = fs.flush_buffers(8);
    let handle = match fs.get_block(sb.data_firstblock + 500) {
        Ok(handle) => handle,
        Err(error) => {
            println!("lab-7 reload block: FAIL: {:?}", error);
            halt();
        }
    };
    let ok = fs
        .block_data(handle)
        .map(|data| data[0] == 0x7a)
        .unwrap_or(false);
    let _ = fs.put_block(handle);
    if !ok {
        println!("lab-7 buffer read-write: FAIL: data did not persist");
        halt();
    }
    println!("lab-7 buffer read-write test: PASS");

    let irqs = virtio::irq_count();
    if irqs == 0 {
        println!("lab-7 virtio irq test: FAIL: no disk interrupt");
        halt();
    }
    println!("lab-7 virtio irq test: PASS count={}", irqs);

    disk_syscall::install(lab7_disk::file::FileLayer::from_fs(fs));
}
