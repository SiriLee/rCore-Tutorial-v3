use core::arch::asm;
use core::ptr::{addr_of_mut, read_volatile, write_bytes, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering};

use lab7_disk::block::{BlockDevice, DiskError};
use lab7_disk::layout::BLOCK_SIZE;

const VIRTIO: usize = 0x1000_1000;
const MAGIC: usize = 0x000;
const VERSION: usize = 0x004;
const DEVICE_ID: usize = 0x008;
const VENDOR_ID: usize = 0x00c;
const DEVICE_FEATURES: usize = 0x010;
const DRIVER_FEATURES: usize = 0x020;
const GUEST_PAGE_SIZE: usize = 0x028;
const QUEUE_SEL: usize = 0x030;
const QUEUE_NUM_MAX: usize = 0x034;
const QUEUE_NUM: usize = 0x038;
const QUEUE_ALIGN: usize = 0x03c;
const QUEUE_PFN: usize = 0x040;
const QUEUE_NOTIFY: usize = 0x050;
const INTERRUPT_STATUS: usize = 0x060;
const INTERRUPT_ACK: usize = 0x064;
const STATUS: usize = 0x070;

const QUEUE_SIZE: usize = 8;
const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;
const BLK_T_IN: u32 = 0;
const BLK_T_OUT: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct Descriptor {
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
}

#[repr(C)]
struct RequestHeader {
    kind: u32,
    reserved: u32,
    sector: u64,
}

#[repr(C, align(4096))]
struct QueueMemory([u8; 8192]);

static mut QUEUE: QueueMemory = QueueMemory([0; 8192]);
static mut LAST_USED: u16 = 0;
static IRQ_COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn irq_count() -> usize {
    IRQ_COUNT.load(Ordering::Acquire)
}

pub struct VirtioBlock;

impl VirtioBlock {
    pub fn init() -> Result<Self, DiskError> {
        if read(MAGIC) != 0x7472_6976
            || read(VERSION) != 1
            || read(DEVICE_ID) != 2
            || read(VENDOR_ID) != 0x554d_4551
        {
            return Err(DiskError::Io);
        }

        write(STATUS, 0);
        write(STATUS, 1);
        write(STATUS, 1 | 2);

        let mut features = read(DEVICE_FEATURES);
        for bit in [5, 7, 11, 12, 27, 28, 29] {
            features &= !(1_u32 << bit);
        }
        write(DRIVER_FEATURES, features);
        write(STATUS, 1 | 2 | 8);
        if read(STATUS) & 8 == 0 {
            return Err(DiskError::Io);
        }

        write(GUEST_PAGE_SIZE, 4096);
        write(QUEUE_SEL, 0);
        if read(QUEUE_NUM_MAX) < QUEUE_SIZE as u32 {
            return Err(DiskError::Io);
        }
        write(QUEUE_NUM, QUEUE_SIZE as u32);
        write(QUEUE_ALIGN, 4096);
        // SAFETY: QUEUE is statically allocated, page aligned, and used only by this driver.
        let queue = addr_of_mut!(QUEUE) as *mut u8;
        unsafe {
            write_bytes(queue, 0, 8192);
            LAST_USED = 0;
        }
        write(QUEUE_PFN, queue as usize as u32 >> 12);
        write(STATUS, 1 | 2 | 8 | 4);
        Ok(Self)
    }

    fn transfer(
        &mut self,
        block: u32,
        data: *mut u8,
        write_to_disk: bool,
    ) -> Result<(), DiskError> {
        let header = RequestHeader {
            kind: if write_to_disk { BLK_T_OUT } else { BLK_T_IN },
            reserved: 0,
            sector: u64::from(block) * (BLOCK_SIZE as u64 / 512),
        };
        let mut status = 0xff_u8;
        let descriptors = [
            Descriptor {
                addr: (&header as *const RequestHeader) as u64,
                len: core::mem::size_of::<RequestHeader>() as u32,
                flags: DESC_F_NEXT,
                next: 1,
            },
            Descriptor {
                addr: data as u64,
                len: BLOCK_SIZE as u32,
                flags: DESC_F_NEXT | if write_to_disk { 0 } else { DESC_F_WRITE },
                next: 2,
            },
            Descriptor {
                addr: (&mut status as *mut u8) as u64,
                len: 1,
                flags: DESC_F_WRITE,
                next: 0,
            },
        ];

        // SAFETY: Boot self-tests run on hart 0. Callers must serialize later requests.
        // DMA targets live until the used ring reports completion.
        unsafe {
            let queue = addr_of_mut!(QUEUE) as *mut u8;
            let desc = queue as *mut Descriptor;
            for (index, descriptor) in descriptors.iter().enumerate() {
                write_volatile(desc.add(index), *descriptor);
            }
            let avail = queue.add(QUEUE_SIZE * core::mem::size_of::<Descriptor>()) as *mut u16;
            let avail_idx = read_volatile(avail.add(1));
            write_volatile(avail.add(2 + avail_idx as usize % QUEUE_SIZE), 0);
            asm!("fence rw, rw");
            write_volatile(avail.add(1), avail_idx.wrapping_add(1));
            asm!("fence rw, rw");
            write(QUEUE_NOTIFY, 0);

            let used_idx = queue.add(4096 + 2) as *const u16;
            while read_volatile(used_idx) == LAST_USED {
                crate::arch::wait_for_interrupt();
            }
            asm!("fence rw, rw");
            LAST_USED = LAST_USED.wrapping_add(1);
        }
        if status == 0 {
            Ok(())
        } else {
            Err(DiskError::Io)
        }
    }
}

impl BlockDevice for VirtioBlock {
    fn read_block(&mut self, block: u32, data: &mut [u8; BLOCK_SIZE]) -> Result<(), DiskError> {
        self.transfer(block, data.as_mut_ptr(), false)
    }

    fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), DiskError> {
        self.transfer(block, data.as_ptr() as *mut u8, true)
    }
}

pub fn interrupt() {
    let status = read(INTERRUPT_STATUS) & 0x3;
    if status != 0 {
        write(INTERRUPT_ACK, status);
        IRQ_COUNT.fetch_add(1, Ordering::AcqRel);
    }
}

fn read(offset: usize) -> u32 {
    // SAFETY: offset is one of the VirtIO-MMIO registers declared above.
    unsafe { read_volatile((VIRTIO + offset) as *const u32) }
}

fn write(offset: usize, value: u32) {
    // SAFETY: offset is one of the writable VirtIO-MMIO registers declared above.
    unsafe { write_volatile((VIRTIO + offset) as *mut u32, value) };
}
