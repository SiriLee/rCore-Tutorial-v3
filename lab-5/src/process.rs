//! First user process: safe ELF loading and private user address space.

use crate::mm::{
    self, frame_alloc, FrameTracker, PageTable, PhysPageNum, PteFlags, VirtAddr, VirtPageNum,
};
use crate::mmap::RegionModel;
use crate::task_context::{self, TaskContext};
use crate::trap_user::{self, UserTrapContext};
use crate::user_access;
use crate::user_image;

/// Fixed virtual address layout shared by Rust and `trap_user.S`.
pub const USER_ENTRY: usize = 0x1000;
pub const TRAMPOLINE: usize = 0x7fff_f000;
pub const TRAP_CONTEXT: usize = TRAMPOLINE - mm::PAGE_SIZE;
pub const USER_STACK_PAGES: usize = 1;
/// The user stack lives above the mmap window, so growing it downwards can
/// never collide with the `[MMAP_BEGIN, MMAP_END)` anonymous mappings.
pub const USER_STACK_TOP: usize = 0x3000_0000;
pub const MAX_OWNED_FRAMES: usize = 384;
pub const KERNEL_STACK_SIZE: usize = 8 * mm::PAGE_SIZE;

/// The single first process still uses one static kernel stack. It must stay
/// page aligned so the trap trampoline can switch to a well-formed S-mode sp.
#[repr(align(4096))]
struct KernelStack([u8; KERNEL_STACK_SIZE]);

static mut USER_KERNEL_STACK: KernelStack = KernelStack([0; KERNEL_STACK_SIZE]);

fn user_kernel_stack_top() -> usize {
    let base = unsafe { core::ptr::addr_of_mut!(USER_KERNEL_STACK.0) as usize };
    let top = base + KERNEL_STACK_SIZE;
    assert_eq!(top & 0xf, 0);
    top
}

const MAX_LOAD_SEGMENTS: usize = 8;
const ELF_PROGRAM_HEADER_SIZE: usize = 56;
const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

const UART_BASE: usize = 0x1000_0000;
const PLIC_BASES: [usize; 3] = [0x0c00_0000, 0x0c00_2000, 0x0c20_1000];

static mut CURRENT: Option<UserProcess> = None;

pub struct UserProcess {
    pub pid: usize,
    pub heap_base: usize,
    pub heap_top: usize,
    pub stack_bottom: usize,
    pub user_stack_pages: usize,
    pub user_stack_top: usize,
    pub entry: usize,
    pub segment_count: usize,
    pub trap_cx_pa: usize,
    page_table: PageTable,
    mmap_regions: RegionModel,
    frames: [Option<FrameTracker>; MAX_OWNED_FRAMES],
}

/// A fully private copy of a user address space, used by the Lab 5 deep-copy
/// self-test and by the next lab's fork preparation.
struct ClonedAddressSpace {
    page_table: PageTable,
    frames: [Option<FrameTracker>; MAX_OWNED_FRAMES],
    mmap_regions: RegionModel,
    copied_pages: usize,
}

impl ClonedAddressSpace {
    fn from_process(parent: &UserProcess) -> Result<Self, &'static str> {
        let mut page_table = PageTable::new().ok_or("clone: cannot allocate a page table")?;
        let mut frames: [Option<FrameTracker>; MAX_OWNED_FRAMES] = core::array::from_fn(|_| None);
        let mut copied_pages = 0usize;

        parent.page_table.for_each_leaf(|vpn, parent_entry| {
            if vpn.addr().0 == TRAMPOLINE {
                // The trampoline is read-only and shared by every process.
                return page_table.map(vpn, parent_entry.ppn(), parent_entry.flags());
            }
            if copied_pages == MAX_OWNED_FRAMES {
                return Err("clone: frame ownership table is full");
            }
            let frame = frame_alloc().ok_or("clone: out of physical frames")?;
            let child_pa = frame.ppn().addr().0;
            let parent_pa = parent_entry.ppn().addr().0;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    parent_pa as *const u8,
                    child_pa as *mut u8,
                    mm::PAGE_SIZE,
                );
            }
            page_table.map(vpn, frame.ppn(), parent_entry.flags())?;
            frames[copied_pages] = Some(frame);
            copied_pages += 1;
            Ok(())
        })?;

        let mmap_regions = parent.mmap_regions.try_clone()?;
        Ok(Self {
            page_table,
            frames,
            mmap_regions,
            copied_pages,
        })
    }
}

struct ElfHeader {
    entry: usize,
    phoff: usize,
    phentsize: usize,
    phnum: usize,
}

struct LoadSegment {
    offset: usize,
    vaddr: usize,
    filesz: usize,
    memsz: usize,
    flags: PteFlags,
    executable: bool,
}

fn read16(data: &[u8], offset: usize) -> Result<u16, &'static str> {
    let end = offset.checked_add(2).ok_or("elf: file offset overflow")?;
    let bytes = data
        .get(offset..end)
        .ok_or("elf: 16-bit field is out of bounds")?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read32(data: &[u8], offset: usize) -> Result<u32, &'static str> {
    let end = offset.checked_add(4).ok_or("elf: file offset overflow")?;
    let bytes = data
        .get(offset..end)
        .ok_or("elf: 32-bit field is out of bounds")?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read64(data: &[u8], offset: usize) -> Result<u64, &'static str> {
    let end = offset.checked_add(8).ok_or("elf: file offset overflow")?;
    let bytes = data
        .get(offset..end)
        .ok_or("elf: 64-bit field is out of bounds")?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn checked_usize(value: u64) -> Result<usize, &'static str> {
    usize::try_from(value).map_err(|_| "elf: field does not fit in usize")
}

fn parse_header(data: &[u8]) -> Result<ElfHeader, &'static str> {
    let ident = data.get(..16).ok_or("elf: truncated ELF identification")?;
    if ident[0] != 0x7f || ident[1] != b'E' || ident[2] != b'L' || ident[3] != b'F' {
        return Err("elf: bad magic");
    }
    if ident[4] != 2 {
        return Err("elf: not a 64-bit ELF");
    }
    if ident[5] != 1 {
        return Err("elf: not little-endian");
    }
    if ident[6] != 1 {
        return Err("elf: unsupported ELF version");
    }

    if read16(data, 16)? != 2 {
        return Err("elf: not an executable");
    }
    if read16(data, 18)? != 243 {
        return Err("elf: not a RISC-V executable");
    }
    if read32(data, 20)? != 1 {
        return Err("elf: unsupported object version");
    }

    let entry = checked_usize(read64(data, 24)?)?;
    let phoff = checked_usize(read64(data, 32)?)?;
    let phentsize = read16(data, 54)? as usize;
    let phnum = read16(data, 56)? as usize;

    if phentsize < ELF_PROGRAM_HEADER_SIZE {
        return Err("elf: program-header entry is too small");
    }
    let table_size = phnum
        .checked_mul(phentsize)
        .ok_or("elf: program-header table overflow")?;
    let table_end = phoff
        .checked_add(table_size)
        .ok_or("elf: program-header table overflow")?;
    if table_end > data.len() {
        return Err("elf: program-header table is out of bounds");
    }

    Ok(ElfHeader {
        entry,
        phoff,
        phentsize,
        phnum,
    })
}

fn parse_load_segment(
    data: &[u8],
    header: &ElfHeader,
    index: usize,
) -> Result<Option<LoadSegment>, &'static str> {
    let offset = index
        .checked_mul(header.phentsize)
        .and_then(|value| value.checked_add(header.phoff))
        .ok_or("elf: program-header offset overflow")?;
    let end = offset
        .checked_add(ELF_PROGRAM_HEADER_SIZE)
        .ok_or("elf: program-header offset overflow")?;
    if end > data.len() {
        return Err("elf: program header is out of bounds");
    }

    if read32(data, offset)? != PT_LOAD {
        return Ok(None);
    }

    let raw_flags = read32(data, offset + 4)?;
    let file_offset = checked_usize(read64(data, offset + 8)?)?;
    let vaddr = checked_usize(read64(data, offset + 16)?)?;
    let filesz = checked_usize(read64(data, offset + 32)?)?;
    let memsz = checked_usize(read64(data, offset + 40)?)?;

    let readable = raw_flags & PF_R != 0;
    let writable = raw_flags & PF_W != 0;
    let executable = raw_flags & PF_X != 0;
    if writable && executable {
        return Err("elf: segment is both writable and executable");
    }
    if writable && !readable {
        return Err("elf: writable segment is not readable");
    }
    if executable && !readable {
        return Err("elf: executable segment is not readable");
    }
    if !(readable || writable || executable) {
        return Err("elf: segment has no access permission");
    }
    if memsz == 0 {
        return Err("elf: empty load segment");
    }
    if filesz > memsz {
        return Err("elf: segment filesz exceeds memsz");
    }
    if vaddr < mm::PAGE_SIZE {
        return Err("elf: segment starts in the null page");
    }

    let vaddr_end = vaddr
        .checked_add(memsz)
        .ok_or("elf: segment virtual range overflow")?;
    if vaddr_end > TRAP_CONTEXT {
        return Err("elf: segment exceeds the user address space");
    }
    let file_end = file_offset
        .checked_add(filesz)
        .ok_or("elf: segment file range overflow")?;
    if file_end > data.len() {
        return Err("elf: segment file range is out of bounds");
    }

    let mut flags = PteFlags::U;
    if readable {
        flags = flags | PteFlags::R;
    }
    if writable {
        flags = flags | PteFlags::W;
    }
    if executable {
        flags = flags | PteFlags::X;
    }

    Ok(Some(LoadSegment {
        offset: file_offset,
        vaddr,
        filesz,
        memsz,
        flags,
        executable,
    }))
}

fn trampoline_pa() -> usize {
    unsafe extern "C" {
        fn user_vector();
    }
    (user_vector as *const () as usize) & !(mm::PAGE_SIZE - 1)
}

fn map_trampoline(page_table: &mut PageTable) -> Result<(), &'static str> {
    let physical = trampoline_pa();
    page_table.map(
        VirtPageNum(TRAMPOLINE / mm::PAGE_SIZE),
        PhysPageNum(physical / mm::PAGE_SIZE),
        PteFlags::R | PteFlags::X,
    )
}

fn keep_frame(
    frames: &mut [Option<FrameTracker>; MAX_OWNED_FRAMES],
    frame: FrameTracker,
) -> Result<(), &'static str> {
    for slot in frames.iter_mut() {
        if slot.is_none() {
            *slot = Some(frame);
            return Ok(());
        }
    }
    Err("process: frame ownership table is full")
}

fn map_segment(
    data: &[u8],
    page_table: &mut PageTable,
    frames: &mut [Option<FrameTracker>; MAX_OWNED_FRAMES],
    segment: &LoadSegment,
) -> Result<(), &'static str> {
    let first_vpn = VirtAddr(segment.vaddr).floor().0;
    let last_vpn = VirtAddr(segment.vaddr + segment.memsz).ceil().0;
    let file_end = segment.vaddr + segment.filesz;

    for vpn in first_vpn..last_vpn {
        let frame = frame_alloc().ok_or("process: cannot allocate a user frame")?;
        let ppn = frame.ppn();
        let page_start = VirtPageNum(vpn).addr().0;
        let copy_start = core::cmp::max(page_start, segment.vaddr);
        let copy_end = core::cmp::min(page_start + mm::PAGE_SIZE, file_end);

        if copy_start < copy_end {
            let source_offset = segment.offset + (copy_start - segment.vaddr);
            let destination = (ppn.addr().0 + (copy_start - page_start)) as *mut u8;
            // The frame allocator zeroed the page; copy only the file-backed
            // prefix. The remaining memsz - filesz bytes stay zero.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr().add(source_offset),
                    destination,
                    copy_end - copy_start,
                );
            }
        }

        // Take ownership before mapping so every success path releases the
        // frame even if a later mapping or allocation fails.
        keep_frame(frames, frame)?;
        page_table.map(VirtPageNum(vpn), ppn, segment.flags)?;
    }
    Ok(())
}

impl UserProcess {
    pub fn from_elf(data: &[u8]) -> Result<Self, &'static str> {
        let header = parse_header(data)?;

        // Fixed allocation order from the handout: page table, trampoline,
        // ELF segments, stack, trap context, kernel stack.
        let mut page_table =
            PageTable::new().ok_or("process: cannot allocate the user page table")?;
        map_trampoline(&mut page_table)?;

        let mut frames: [Option<FrameTracker>; MAX_OWNED_FRAMES] = core::array::from_fn(|_| None);
        let mut ranges = [(0usize, 0usize); MAX_LOAD_SEGMENTS];
        let mut range_count = 0usize;
        let mut segment_count = 0usize;
        let mut max_end = 0usize;
        let mut entry_in_executable_segment = false;

        for index in 0..header.phnum {
            let Some(segment) = parse_load_segment(data, &header, index)? else {
                continue;
            };

            let first_vpn = VirtAddr(segment.vaddr).floor().0;
            let last_vpn = VirtAddr(segment.vaddr + segment.memsz).ceil().0;
            for (start, end) in ranges.iter().take(range_count) {
                if first_vpn < *end && *start < last_vpn {
                    return Err("elf: overlapping load segments");
                }
            }
            if range_count == MAX_LOAD_SEGMENTS {
                return Err("elf: too many load segments");
            }
            ranges[range_count] = (first_vpn, last_vpn);
            range_count += 1;

            if segment.executable
                && header.entry >= segment.vaddr
                && header.entry < segment.vaddr + segment.memsz
            {
                entry_in_executable_segment = true;
            }

            map_segment(data, &mut page_table, &mut frames, &segment)?;
            max_end = core::cmp::max(max_end, segment.vaddr + segment.memsz);
            segment_count += 1;
        }

        if segment_count == 0 {
            return Err("elf: no loadable segments");
        }
        if !entry_in_executable_segment {
            return Err("elf: entry is not inside an executable load segment");
        }

        let stack_size = USER_STACK_PAGES
            .checked_mul(mm::PAGE_SIZE)
            .ok_or("process: stack size overflow")?;
        let stack_bottom = USER_STACK_TOP
            .checked_sub(stack_size)
            .ok_or("process: stack address overflow")?;
        if stack_bottom < crate::user_vm::MMAP_END {
            return Err("process: user stack is below the mmap boundary");
        }
        if max_end > stack_bottom {
            return Err("process: ELF data overlaps the user stack");
        }
        let user_sp = USER_STACK_TOP;

        for page in 0..USER_STACK_PAGES {
            let vpn = VirtPageNum(stack_bottom / mm::PAGE_SIZE + page);
            let frame = frame_alloc().ok_or("process: cannot allocate a user stack frame")?;
            let ppn = frame.ppn();
            keep_frame(&mut frames, frame)?;
            page_table.map(vpn, ppn, PteFlags::R | PteFlags::W | PteFlags::U)?;
        }

        let trap_frame = frame_alloc().ok_or("process: cannot allocate the trap-context frame")?;
        let trap_cx_pa = trap_frame.ppn().addr().0;
        let trap_cx_ppn = trap_frame.ppn();
        keep_frame(&mut frames, trap_frame)?;
        // The trampoline switches to the kernel page table and then passes
        // TRAP_CONTEXT to Rust; make the same virtual address valid there.
        mm::kernel_map(
            VirtPageNum(TRAP_CONTEXT / mm::PAGE_SIZE),
            trap_cx_ppn,
            PteFlags::R | PteFlags::W,
        )?;
        page_table.map(
            VirtPageNum(TRAP_CONTEXT / mm::PAGE_SIZE),
            trap_cx_ppn,
            PteFlags::R | PteFlags::W,
        )?;

        let kernel_sp = user_kernel_stack_top();

        let context = UserTrapContext::app_init_context(
            header.entry,
            user_sp,
            mm::kernel_token(),
            kernel_sp,
            trap_user::user_trap_handler as *const () as usize,
        );
        unsafe {
            (trap_cx_pa as *mut UserTrapContext).write(context);
        }

        Ok(Self {
            pid: 0,
            heap_base: max_end,
            heap_top: max_end,
            stack_bottom,
            user_stack_pages: USER_STACK_PAGES,
            user_stack_top: user_sp,
            entry: header.entry,
            segment_count,
            trap_cx_pa,
            page_table,
            mmap_regions: RegionModel::new(),
            frames,
        })
    }

    pub fn token(&self) -> usize {
        self.page_table.token()
    }

    pub fn kernel_sp(&self) -> usize {
        user_kernel_stack_top()
    }

    fn owner_of(&self, va: usize) -> Option<PhysPageNum> {
        let entry = self.page_table.translate(VirtAddr(va).floor())?;
        self.frames.iter().find_map(|frame| {
            frame
                .as_ref()
                .filter(|frame| frame.ppn() == entry.ppn())
                .map(FrameTracker::ppn)
        })
    }

    fn map_owned(&mut self, va: usize) -> Result<(), &'static str> {
        let slot = self
            .frames
            .iter()
            .position(Option::is_none)
            .ok_or("process: frame ownership table is full")?;
        let frame = frame_alloc().ok_or("process: cannot allocate a user frame")?;
        let ppn = frame.ppn();
        self.page_table.map(
            VirtAddr(va).floor(),
            ppn,
            PteFlags::U | PteFlags::R | PteFlags::W,
        )?;
        self.frames[slot] = Some(frame);
        Ok(())
    }

    fn unmap_owned(&mut self, va: usize) -> Result<(), &'static str> {
        let entry = self
            .page_table
            .translate(VirtAddr(va).floor())
            .ok_or("process: page is not mapped")?;
        let slot = self
            .frames
            .iter()
            .position(|frame| {
                frame
                    .as_ref()
                    .is_some_and(|frame| frame.ppn() == entry.ppn())
            })
            .ok_or("process: user page has no owner")?;
        self.page_table.unmap(VirtAddr(va).floor())?;
        self.frames[slot].take();
        Ok(())
    }

    fn set_brk(&mut self, new_top: usize) -> Result<usize, &'static str> {
        if new_top == 0 {
            return Ok(self.heap_top);
        }
        if new_top < self.heap_base || new_top > crate::user_vm::MMAP_BEGIN {
            return Err("process: heap boundary violation");
        }

        let old_end = VirtAddr(self.heap_top).ceil().0 * mm::PAGE_SIZE;
        let new_end = VirtAddr(new_top).ceil().0 * mm::PAGE_SIZE;
        if new_end > old_end {
            let mut page = old_end;
            while page < new_end {
                if let Err(error) = self.map_owned(page) {
                    for rollback in (old_end..page).step_by(mm::PAGE_SIZE) {
                        let _ = self.unmap_owned(rollback);
                    }
                    return Err(error);
                }
                page += mm::PAGE_SIZE;
            }
        } else if new_end < old_end {
            // Preflight ownership before unmapping anything, so a failure leaves
            // the heap and the page table unchanged.
            for page in (new_end..old_end).step_by(mm::PAGE_SIZE) {
                if self.owner_of(page).is_none() {
                    return Err("process: heap page is not owned");
                }
            }
            for page in (new_end..old_end).step_by(mm::PAGE_SIZE) {
                self.unmap_owned(page)?;
            }
        }

        self.heap_top = new_top;
        Ok(new_top)
    }

    fn grow_stack(&mut self, fault_addr: usize) -> Result<(), &'static str> {
        if fault_addr >= self.stack_bottom {
            return Err("process: stack fault is not below the stack bottom");
        }
        if fault_addr < crate::user_vm::MMAP_END {
            return Err("process: stack fault is below the mmap boundary");
        }

        let new_bottom = fault_addr & !(mm::PAGE_SIZE - 1);
        if (USER_STACK_TOP - new_bottom) / mm::PAGE_SIZE > crate::user_vm::MAX_STACK_PAGES {
            return Err("process: stack limit exceeded");
        }

        // Never overwrite an existing mapping: a fault may span several pages.
        for page in (new_bottom..self.stack_bottom).step_by(mm::PAGE_SIZE) {
            if self.page_table.translate(VirtAddr(page).floor()).is_some() {
                return Err("process: stack growth overlaps a mapped page");
            }
        }

        let mut page = new_bottom;
        while page < self.stack_bottom {
            if let Err(error) = self.map_owned(page) {
                for rollback in (new_bottom..page).step_by(mm::PAGE_SIZE) {
                    let _ = self.unmap_owned(rollback);
                }
                return Err(error);
            }
            page += mm::PAGE_SIZE;
        }

        self.stack_bottom = new_bottom;
        self.user_stack_pages = (USER_STACK_TOP - new_bottom) / mm::PAGE_SIZE;
        Ok(())
    }

    fn mmap(&mut self, begin: usize, len: usize) -> Result<usize, &'static str> {
        if len == 0 {
            return Err("process: mmap length is zero");
        }
        if begin != 0 && begin % mm::PAGE_SIZE != 0 {
            return Err("process: mmap begin is not page aligned");
        }
        let pages = len
            .checked_add(mm::PAGE_SIZE - 1)
            .ok_or("process: mmap length overflow")?
            / mm::PAGE_SIZE;
        let start = if begin == 0 {
            self.mmap_regions.first_fit(pages)?
        } else {
            begin / mm::PAGE_SIZE
        };
        let end = start
            .checked_add(pages)
            .ok_or("process: mmap range overflow")?;
        if start < crate::user_vm::MMAP_BEGIN / mm::PAGE_SIZE
            || end > crate::user_vm::MMAP_END / mm::PAGE_SIZE
        {
            return Err("process: mmap range is outside the mmap window");
        }

        // Validate the whole range before allocating any physical frame.
        self.mmap_regions.check_free(start, pages)?;
        let mut page = start;
        while page < end {
            if let Err(error) = self.map_owned(page * mm::PAGE_SIZE) {
                for rollback in start..page {
                    let _ = self.unmap_owned(rollback * mm::PAGE_SIZE);
                }
                return Err(error);
            }
            page += 1;
        }

        if let Err(error) = self.mmap_regions.map(start, pages) {
            for rollback in start..end {
                let _ = self.unmap_owned(rollback * mm::PAGE_SIZE);
            }
            return Err(error);
        }
        Ok(start * mm::PAGE_SIZE)
    }

    fn munmap(&mut self, begin: usize, len: usize) -> Result<(), &'static str> {
        if len == 0 || begin % mm::PAGE_SIZE != 0 || len % mm::PAGE_SIZE != 0 {
            return Err("process: munmap alignment or length is invalid");
        }
        let start = begin / mm::PAGE_SIZE;
        let pages = len / mm::PAGE_SIZE;
        let end = start
            .checked_add(pages)
            .ok_or("process: munmap range overflow")?;
        if start < crate::user_vm::MMAP_BEGIN / mm::PAGE_SIZE
            || end > crate::user_vm::MMAP_END / mm::PAGE_SIZE
        {
            return Err("process: munmap range is outside the mmap window");
        }

        // Validate region ownership and every PTE before any metadata or PTE
        // mutation. This also reserves the split node inside `unmap` before the
        // first page is unmapped.
        self.mmap_regions.check_contained(start, pages)?;
        for page in start..end {
            if self.owner_of(page * mm::PAGE_SIZE).is_none() {
                return Err("process: munmap page has no owner");
            }
        }
        self.mmap_regions.unmap(start, pages)?;
        for page in start..end {
            self.unmap_owned(page * mm::PAGE_SIZE)?;
        }
        Ok(())
    }

    /// Deep-copy the current address space, verify isolation, then destroy the
    /// copy and confirm that every frame and mmap node was returned.
    fn test_deep_copy(&self) -> bool {
        let before_frames = mm::free_frame_count();
        let before_nodes = crate::mmap::pool_free_count();

        let result = (|| -> Result<(), &'static str> {
            let child = ClonedAddressSpace::from_process(self)?;
            let mut checked = 0usize;
            self.page_table.for_each_leaf(|vpn, parent_entry| {
                let child_entry = child
                    .page_table
                    .translate(vpn)
                    .ok_or("clone: child mapping is missing")?;
                if child_entry.flags().bits() != parent_entry.flags().bits() {
                    return Err("clone: child permissions differ");
                }
                if vpn.addr().0 == TRAMPOLINE {
                    if child_entry.ppn() != parent_entry.ppn() {
                        return Err("clone: trampoline must be shared");
                    }
                    return Ok(());
                }
                if child_entry.ppn() == parent_entry.ppn() {
                    return Err("clone: child still shares a user frame");
                }
                let parent_data = unsafe {
                    core::slice::from_raw_parts(
                        parent_entry.ppn().addr().0 as *const u8,
                        mm::PAGE_SIZE,
                    )
                };
                let child_data = unsafe {
                    core::slice::from_raw_parts(
                        child_entry.ppn().addr().0 as *const u8,
                        mm::PAGE_SIZE,
                    )
                };
                if parent_data != child_data {
                    return Err("clone: child page content differs");
                }
                checked += 1;
                Ok(())
            })?;
            if checked != child.copied_pages {
                return Err("clone: copied page count mismatch");
            }
            if !self.mmap_regions.regions_equal(&child.mmap_regions) {
                return Err("clone: mmap regions differ");
            }

            // Modify a private page in the child and prove the parent page is
            // unchanged.
            let vpn = if self.heap_top > self.heap_base {
                VirtAddr(self.heap_top - 1).floor()
            } else {
                VirtAddr(self.stack_bottom).floor()
            };
            let parent_entry = self
                .page_table
                .translate(vpn)
                .ok_or("clone: parent isolation page is missing")?;
            let child_entry = child
                .page_table
                .translate(vpn)
                .ok_or("clone: child isolation page is missing")?;
            let parent_byte = unsafe { (parent_entry.ppn().addr().0 as *const u8).read_volatile() };
            unsafe {
                (child_entry.ppn().addr().0 as *mut u8).write_volatile(parent_byte ^ 0xff);
            }
            if unsafe { (parent_entry.ppn().addr().0 as *const u8).read_volatile() } != parent_byte
            {
                return Err("clone: child write leaked into the parent");
            }
            Ok(())
        })();

        // The child is dropped inside the closure, before the counters are read.
        result.is_ok()
            && mm::free_frame_count() == before_frames
            && crate::mmap::pool_free_count() == before_nodes
    }

    fn check_page(
        &self,
        va: usize,
        readable: bool,
        writable: bool,
        executable: bool,
        user: bool,
        what: &'static str,
    ) -> bool {
        let Some(entry) = self.page_table.translate(VirtAddr(va).floor()) else {
            println!("lab-5 layout: {} page {:#x} is not mapped", what, va);
            return false;
        };
        let flags = entry.flags();
        if flags.contains(PteFlags::R) != readable
            || flags.contains(PteFlags::W) != writable
            || flags.contains(PteFlags::X) != executable
            || flags.contains(PteFlags::U) != user
        {
            println!(
                "lab-5 layout: {} page {:#x} has flags {:#x}",
                what,
                va,
                flags.bits()
            );
            return false;
        }
        true
    }

    fn check_guard_page(&self) -> bool {
        if self.user_stack_pages == 0 {
            println!("lab-5 layout: user stack has no pages");
            return false;
        }
        let guard = self.stack_bottom - mm::PAGE_SIZE;
        if self.page_table.translate(VirtAddr(guard).floor()).is_some() {
            println!("lab-5 layout: guard page {:#x} is mapped", guard);
            return false;
        }
        true
    }

    fn owned_frames(&self) -> usize {
        self.frames.iter().filter(|frame| frame.is_some()).count()
    }

    fn check_trap_context(&self) -> bool {
        let Some(entry) = self.page_table.translate(VirtAddr(TRAP_CONTEXT).floor()) else {
            println!("lab-5 layout: trap-context page is not mapped");
            return false;
        };
        let flags = entry.flags();
        if entry.ppn().0 != self.trap_cx_pa / mm::PAGE_SIZE
            || !flags.contains(PteFlags::R)
            || !flags.contains(PteFlags::W)
            || flags.contains(PteFlags::X)
            || flags.contains(PteFlags::U)
        {
            println!(
                "lab-5 layout: trap-context page {:#x} has ppn={:#x} flags={:#x}",
                TRAP_CONTEXT,
                entry.ppn().0,
                flags.bits()
            );
            return false;
        }
        true
    }

    fn check_trampoline(&self) -> bool {
        let physical = trampoline_pa();
        let Some(entry) = self.page_table.translate(VirtAddr(TRAMPOLINE).floor()) else {
            println!("lab-5 layout: trampoline page is not mapped");
            return false;
        };
        let flags = entry.flags();
        if entry.ppn().0 != physical / mm::PAGE_SIZE
            || !flags.contains(PteFlags::R)
            || !flags.contains(PteFlags::X)
            || flags.contains(PteFlags::W)
            || flags.contains(PteFlags::U)
        {
            println!(
                "lab-5 layout: trampoline page {:#x} has ppn={:#x} flags={:#x}",
                TRAMPOLINE,
                entry.ppn().0,
                flags.bits()
            );
            return false;
        }
        true
    }

    fn check_device_isolation(&self) -> bool {
        let mut ok = true;
        for base in core::iter::once(UART_BASE).chain(PLIC_BASES.into_iter()) {
            if self.page_table.translate(VirtAddr(base).floor()).is_some() {
                println!(
                    "lab-5 layout: device page {:#x} leaked into the user page table",
                    base
                );
                ok = false;
            }
        }
        ok
    }

    /// Verify every required leaf PTE and the absence of guard/device mappings.
    pub fn layout_check(&self) -> bool {
        if self.heap_top < self.heap_base || self.heap_top > crate::user_vm::MMAP_BEGIN {
            println!(
                "lab-5 layout: invalid heap top {:#x} (base {:#x})",
                self.heap_top, self.heap_base
            );
            return false;
        }
        if self.owned_frames() < 2 + self.user_stack_pages {
            println!(
                "lab-5 layout: only {} owned frames for {} stack pages",
                self.owned_frames(),
                self.user_stack_pages
            );
            return false;
        }

        let stack_page = self.stack_bottom;
        self.check_page(self.entry, true, false, true, true, "code")
            && self.check_page(stack_page, true, true, false, true, "user stack")
            && self.check_guard_page()
            && self.check_trap_context()
            && self.check_trampoline()
            && self.check_device_isolation()
    }
}

pub fn current() -> &'static mut UserProcess {
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(CURRENT);
        slot.as_mut().expect("lab-5: no current process")
    }
}

pub fn install(process: UserProcess) {
    unsafe {
        *core::ptr::addr_of_mut!(CURRENT) = Some(process);
    }
}

pub fn copy_to_user(address: usize, source: &[u8]) -> Result<(), &'static str> {
    let process = current();
    user_access::copy_to_user(&process.page_table, address, source)
}

pub fn copy_from_user(address: usize, destination: &mut [u8]) -> Result<(), &'static str> {
    let process = current();
    user_access::copy_from_user(&process.page_table, address, destination)
}

pub fn copy_string_from_user(
    address: usize,
    destination: &mut [u8],
) -> Result<usize, &'static str> {
    let process = current();
    user_access::copy_string_from_user(&process.page_table, address, destination)
}

/// Leaf permissions for `address`, or `None` when it is not user-mapped.
pub fn user_page_flags(address: usize) -> Option<PteFlags> {
    let process = current();
    process
        .page_table
        .translate(VirtAddr(address).floor())
        .map(|entry| entry.flags())
}

/// Whether `[address, address + len)` lies inside the current heap range.
pub fn heap_contains(address: usize, len: usize) -> bool {
    let process = current();
    address
        .checked_add(len)
        .is_some_and(|end| address >= process.heap_base && end <= process.heap_top)
}

pub fn brk_current(new_top: usize) -> Result<usize, &'static str> {
    current().set_brk(new_top)
}

pub fn grow_current_stack(fault_addr: usize) -> Result<(), &'static str> {
    current().grow_stack(fault_addr)
}

pub fn mmap_current(begin: usize, len: usize) -> Result<usize, &'static str> {
    current().mmap(begin, len)
}

pub fn munmap_current(begin: usize, len: usize) -> Result<(), &'static str> {
    current().munmap(begin, len)
}

pub fn test_current_deep_copy() -> bool {
    current().test_deep_copy()
}

fn elf_reject_test() -> bool {
    fn rejects(data: &[u8]) -> bool {
        UserProcess::from_elf(data).is_err()
    }

    let before = mm::free_frame_count();
    // The embedded ELF has four program headers, so copy enough bytes for the
    // entire program-header table before mutating individual fields.
    let mut image = [0u8; 320];
    image.copy_from_slice(&user_image::USER_ELF[..320]);

    if !rejects(&[]) || !rejects(&user_image::USER_ELF[..64]) {
        return false;
    }

    let mut bad = image;
    bad[0] = 0; // bad magic
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[4] = 1; // ELF32
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[18..20].copy_from_slice(&0u16.to_le_bytes()); // wrong machine
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[32..40].copy_from_slice(&0x1000u64.to_le_bytes()); // phoff out of range
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[68..72].copy_from_slice(&7u32.to_le_bytes()); // W|X segment
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[96..104].copy_from_slice(&0x200u64.to_le_bytes()); // filesz > memsz
    bad[104..112].copy_from_slice(&0x100u64.to_le_bytes());
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[72..80].copy_from_slice(&0x1000u64.to_le_bytes()); // file range OOB
    bad[96..104].copy_from_slice(&0x100u64.to_le_bytes());
    bad[104..112].copy_from_slice(&0x100u64.to_le_bytes());
    if !rejects(&bad) {
        return false;
    }

    let mut bad = image;
    bad[24..32].copy_from_slice(&0x2000u64.to_le_bytes()); // entry outside LOAD
    bad[72..80].copy_from_slice(&0u64.to_le_bytes());
    bad[80..88].copy_from_slice(&0x1000u64.to_le_bytes());
    bad[96..104].copy_from_slice(&4u64.to_le_bytes());
    bad[104..112].copy_from_slice(&0x100u64.to_le_bytes());
    if !rejects(&bad) {
        return false;
    }

    mm::free_frame_count() == before
}

fn halt() -> ! {
    loop {
        crate::arch::wait_for_interrupt();
    }
}

/// Load `USER_ELF`, verify its address space and enter U-mode.
///
/// Only hart 0 runs this path; hart 1 remains in the kernel trap loop.
pub fn start() -> ! {
    if !elf_reject_test() {
        println!("lab-4 elf reject test: FAIL");
        halt();
    }
    println!("lab-4 elf reject test: PASS");

    let process = match UserProcess::from_elf(user_image::USER_ELF) {
        Ok(process) => process,
        Err(error) => {
            println!("lab-4 elf load: FAIL: {}", error);
            halt();
        }
    };
    println!(
        "lab-4 elf: pid={} entry={:#x} segments={}",
        process.pid, process.entry, process.segment_count
    );

    if !trap_user::layout_ok() {
        println!("lab-4 context test: FAIL");
        halt();
    }
    println!("lab-4 context test: PASS");

    if !process.layout_check() {
        println!("lab-4 address-space test: FAIL");
        halt();
    }
    println!("lab-4 address-space test: PASS");

    let kernel_sp = process.kernel_sp();
    install(process);

    // `init` disables S-mode interrupts before pointing stvec at the
    // trampoline. `sret` re-enables them from the saved SPIE bit after the
    // user page table is active.
    trap_user::init();

    let mut current = TaskContext::zero();
    let mut next = TaskContext::zero();
    next.goto_trap_return(kernel_sp);
    unsafe {
        task_context::switch(&mut current, &mut next);
    }
    halt()
}
