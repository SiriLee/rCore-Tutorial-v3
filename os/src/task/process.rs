use super::TaskControlBlock;
use super::id::RecycleAllocator;
use super::manager::insert_into_pid2process;
use super::{PidHandle, pid_alloc};
use super::{SignalFlags, add_task};
use crate::config::PAGE_SIZE;
use crate::fs::{File, Stdin, Stdout};
use crate::mm::{ElfInfo, KERNEL_SPACE, MemorySet, translated_refmut};
use crate::sync::{Condvar, Mutex, Semaphore, UPIntrFreeCell, UPIntrRefMut};
use crate::trap::{TrapContext, trap_handler};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;

/// The system-call convention a process follows.  It is a property of the
/// process (not of an individual thread), because the address space, file
/// descriptor table and signal state are all process-wide.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Abi {
    RCore,
    Linux,
}

pub struct ProcessControlBlock {
    // immutable
    pub pid: PidHandle,
    // mutable
    inner: UPIntrFreeCell<ProcessControlBlockInner>,
}

pub struct ProcessControlBlockInner {
    pub is_zombie: bool,
    pub memory_set: MemorySet,
    pub abi: Abi,
    /// Current Linux program break (`brk`) and the address at which the heap
    /// must stop (the bottom of the user stack).
    pub program_break: usize,
    pub heap_limit: usize,
    /// Next address handed out by anonymous `mmap`.
    pub mmap_base: usize,
    pub parent: Option<Weak<ProcessControlBlock>>,
    pub children: Vec<Arc<ProcessControlBlock>>,
    pub exit_code: i32,
    pub fd_table: Vec<Option<Arc<dyn File + Send + Sync>>>,
    pub signals: SignalFlags,
    pub tasks: Vec<Option<Arc<TaskControlBlock>>>,
    pub task_res_allocator: RecycleAllocator,
    pub mutex_list: Vec<Option<Arc<dyn Mutex>>>,
    pub semaphore_list: Vec<Option<Arc<Semaphore>>>,
    pub condvar_list: Vec<Option<Arc<Condvar>>>,
}

impl ProcessControlBlockInner {
    #[allow(unused)]
    pub fn get_user_token(&self) -> usize {
        self.memory_set.token()
    }

    pub fn alloc_fd(&mut self) -> usize {
        if let Some(fd) = (0..self.fd_table.len()).find(|fd| self.fd_table[*fd].is_none()) {
            fd
        } else {
            self.fd_table.push(None);
            self.fd_table.len() - 1
        }
    }

    pub fn alloc_tid(&mut self) -> usize {
        self.task_res_allocator.alloc()
    }

    pub fn dealloc_tid(&mut self, tid: usize) {
        self.task_res_allocator.dealloc(tid)
    }

    pub fn thread_count(&self) -> usize {
        self.tasks.len()
    }

    pub fn get_task(&self, tid: usize) -> Arc<TaskControlBlock> {
        self.tasks[tid].as_ref().unwrap().clone()
    }
}

const AT_NULL: usize = 0;
const AT_PHDR: usize = 3;
const AT_PHENT: usize = 4;
const AT_PHNUM: usize = 5;
const AT_PAGESZ: usize = 6;
const AT_BASE: usize = 7;
const AT_FLAGS: usize = 8;
const AT_ENTRY: usize = 9;
const AT_UID: usize = 11;
const AT_EUID: usize = 12;
const AT_GID: usize = 13;
const AT_EGID: usize = 14;
const AT_HWCAP: usize = 16;
const AT_CLKTCK: usize = 17;
const AT_SECURE: usize = 23;
const AT_RANDOM: usize = 25;
const AT_EXECFN: usize = 31;

fn put_usize(token: usize, addr: usize, value: usize) {
    *translated_refmut(token, addr as *mut usize) = value;
}

fn put_bytes(token: usize, addr: usize, bytes: &[u8]) {
    for (i, byte) in bytes.iter().enumerate() {
        *translated_refmut(token, (addr + i) as *mut u8) = *byte;
    }
}

/// The original rCore convention: the `argv` array lives on the user stack,
/// while `argc` and `argv` are also passed in `a0`/`a1`.
fn init_rcore_stack(token: usize, stack_top: usize, args: &[String]) -> (usize, usize) {
    let mut user_sp = stack_top;
    user_sp -= (args.len() + 1) * core::mem::size_of::<usize>();
    let argv_base = user_sp;
    for i in 0..=args.len() {
        put_usize(token, argv_base + i * core::mem::size_of::<usize>(), 0);
    }
    for (i, arg) in args.iter().enumerate() {
        user_sp -= arg.len() + 1;
        put_usize(
            token,
            argv_base + i * core::mem::size_of::<usize>(),
            user_sp,
        );
        put_bytes(token, user_sp, arg.as_bytes());
        *translated_refmut(token, (user_sp + arg.len()) as *mut u8) = 0;
    }
    // make the user_sp aligned to 8B for k210 platform
    user_sp -= user_sp % core::mem::size_of::<usize>();
    (user_sp, argv_base)
}

/// Linux process startup layout:
///
/// ```text
/// sp -> argc
///       argv[0..argc-1]
///       NULL
///       envp[0..]
///       NULL
///       auxv (type, value) pairs
///       AT_NULL
/// ```
///
/// The stack pointer must be 16-byte aligned.  Strings and the AT_RANDOM
/// bytes are placed above the pointer arrays.
fn init_linux_stack(
    token: usize,
    stack_top: usize,
    args: &[String],
    envp: &[String],
    info: &ElfInfo,
) -> (usize, usize) {
    let mut sp = stack_top & !0xf;

    // Place argument strings from high addresses to low addresses.
    let mut arg_ptrs = Vec::with_capacity(args.len());
    for arg in args.iter().rev() {
        sp -= arg.len() + 1;
        put_bytes(token, sp, arg.as_bytes());
        *translated_refmut(token, (sp + arg.len()) as *mut u8) = 0;
        arg_ptrs.push(sp);
    }
    arg_ptrs.reverse();

    let mut env_ptrs = Vec::with_capacity(envp.len());
    for env in envp.iter().rev() {
        sp -= env.len() + 1;
        put_bytes(token, sp, env.as_bytes());
        *translated_refmut(token, (sp + env.len()) as *mut u8) = 0;
        env_ptrs.push(sp);
    }
    env_ptrs.reverse();

    // AT_RANDOM points to 16 bytes of randomness.  A deterministic pattern is
    // sufficient for the prototype; the ABI only requires readable bytes.
    sp -= 16;
    let random_addr = sp;
    for i in 0..16 {
        *translated_refmut(token, (sp + i) as *mut u8) = (0x5a + i) as u8;
    }

    sp &= !0xf;

    let execfn = arg_ptrs.first().copied().unwrap_or(0);
    let auxv = [
        (AT_PHDR, info.phdr),
        (AT_PHENT, info.phent),
        (AT_PHNUM, info.phnum),
        (AT_PAGESZ, PAGE_SIZE),
        (AT_BASE, 0),
        (AT_FLAGS, 0),
        (AT_ENTRY, info.entry),
        (AT_UID, 0),
        (AT_EUID, 0),
        (AT_GID, 0),
        (AT_EGID, 0),
        (AT_HWCAP, 0),
        (AT_CLKTCK, 100),
        (AT_SECURE, 0),
        (AT_RANDOM, random_addr),
        (AT_EXECFN, execfn),
        (AT_NULL, 0),
    ];

    // One NULL for envp, the envp pointers, one NULL terminating argv, the
    // argv pointers, and one word for argc itself.
    let total = auxv.len() * 16 + 8 + envp.len() * 8 + 8 + args.len() * 8 + 8;
    let pad = (16 - total % 16) % 16;
    if pad != 0 {
        sp -= pad;
        put_usize(token, sp, 0);
    }

    for &(kind, value) in auxv.iter().rev() {
        sp -= 16;
        put_usize(token, sp, kind);
        put_usize(token, sp + 8, value);
    }
    // environment terminator
    sp -= 8;
    put_usize(token, sp, 0);
    for &ptr in env_ptrs.iter().rev() {
        sp -= 8;
        put_usize(token, sp, ptr);
    }
    // argv terminator
    sp -= 8;
    put_usize(token, sp, 0);
    for &ptr in arg_ptrs.iter().rev() {
        sp -= 8;
        put_usize(token, sp, ptr);
    }
    sp -= 8;
    put_usize(token, sp, args.len());
    let argv_base = sp + 8;
    (sp, argv_base)
}

impl ProcessControlBlock {
    pub fn inner_exclusive_access(&self) -> UPIntrRefMut<'_, ProcessControlBlockInner> {
        self.inner.exclusive_access()
    }

    pub fn new(elf_data: &[u8]) -> Arc<Self> {
        // memory_set with elf program headers/trampoline/trap context/user stack
        let (memory_set, elf_info) = MemorySet::from_elf(elf_data);
        // allocate a pid
        let pid_handle = pid_alloc();
        let process = Arc::new(Self {
            pid: pid_handle,
            inner: unsafe {
                UPIntrFreeCell::new(ProcessControlBlockInner {
                    is_zombie: false,
                    memory_set,
                    abi: Abi::RCore,
                    program_break: elf_info.brk,
                    heap_limit: elf_info.ustack_base,
                    mmap_base: 0x4000_0000,
                    parent: None,
                    children: Vec::new(),
                    exit_code: 0,
                    fd_table: vec![
                        // 0 -> stdin
                        Some(Arc::new(Stdin)),
                        // 1 -> stdout
                        Some(Arc::new(Stdout)),
                        // 2 -> stderr
                        Some(Arc::new(Stdout)),
                    ],
                    signals: SignalFlags::empty(),
                    tasks: Vec::new(),
                    task_res_allocator: RecycleAllocator::new(),
                    mutex_list: Vec::new(),
                    semaphore_list: Vec::new(),
                    condvar_list: Vec::new(),
                })
            },
        });
        // create a main thread, we should allocate ustack and trap_cx here
        let task = Arc::new(TaskControlBlock::new(
            Arc::clone(&process),
            elf_info.ustack_base,
            true,
        ));
        // prepare trap_cx of main thread
        let task_inner = task.inner_exclusive_access();
        let trap_cx = task_inner.get_trap_cx();
        let ustack_top = task_inner.res.as_ref().unwrap().ustack_top();
        let kstack_top = task.kstack.get_top();
        drop(task_inner);
        *trap_cx = TrapContext::app_init_context(
            elf_info.entry,
            ustack_top,
            KERNEL_SPACE.exclusive_access().token(),
            kstack_top,
            linker_symbol_addr!(trap_handler),
        );
        // add main thread to the process
        let mut process_inner = process.inner_exclusive_access();
        process_inner.tasks.push(Some(Arc::clone(&task)));
        drop(process_inner);
        insert_into_pid2process(process.getpid(), Arc::clone(&process));
        // add main thread to scheduler
        add_task(task);
        process
    }

    /// Only support processes with a single thread.
    pub fn exec(self: &Arc<Self>, elf_data: &[u8], args: Vec<String>, envp: Vec<String>, abi: Abi) {
        assert_eq!(self.inner_exclusive_access().thread_count(), 1);
        // memory_set with elf program headers/trampoline/trap context/user stack
        let (memory_set, elf_info) = MemorySet::from_elf(elf_data);
        let new_token = memory_set.token();
        // substitute memory_set and record the new process-wide conventions
        {
            let mut inner = self.inner_exclusive_access();
            inner.memory_set = memory_set;
            inner.abi = abi;
            inner.program_break = elf_info.brk;
            inner.heap_limit = elf_info.ustack_base;
            inner.mmap_base = 0x4000_0000;
        }
        // then we alloc user resource for main thread again
        // since memory_set has been changed
        let task = self.inner_exclusive_access().get_task(0);
        let mut task_inner = task.inner_exclusive_access();
        task_inner.res.as_mut().unwrap().ustack_base = elf_info.ustack_base;
        task_inner.res.as_mut().unwrap().alloc_user_res();
        task_inner.trap_cx_ppn = task_inner.res.as_mut().unwrap().trap_cx_ppn();
        let stack_top = task_inner.res.as_mut().unwrap().ustack_top();
        let (user_sp, argv_base) = match abi {
            Abi::RCore => init_rcore_stack(new_token, stack_top, &args),
            Abi::Linux => init_linux_stack(new_token, stack_top, &args, &envp, &elf_info),
        };
        // initialize trap_cx
        let mut trap_cx = TrapContext::app_init_context(
            elf_info.entry,
            user_sp,
            KERNEL_SPACE.exclusive_access().token(),
            task.kstack.get_top(),
            linker_symbol_addr!(trap_handler),
        );
        trap_cx.x[10] = args.len();
        trap_cx.x[11] = argv_base;
        *task_inner.get_trap_cx() = trap_cx;
    }

    /// Only support processes with a single thread.
    pub fn fork(self: &Arc<Self>) -> Arc<Self> {
        let mut parent = self.inner_exclusive_access();
        assert_eq!(parent.thread_count(), 1);
        // clone parent's memory_set completely including trampoline/ustacks/trap_cxs
        let memory_set = MemorySet::from_existed_user(&parent.memory_set);
        // alloc a pid
        let pid = pid_alloc();
        let abi = parent.abi;
        let program_break = parent.program_break;
        let heap_limit = parent.heap_limit;
        let mmap_base = parent.mmap_base;
        // copy fd table
        let mut new_fd_table: Vec<Option<Arc<dyn File + Send + Sync>>> = Vec::new();
        for fd in parent.fd_table.iter() {
            if let Some(file) = fd {
                new_fd_table.push(Some(file.clone()));
            } else {
                new_fd_table.push(None);
            }
        }
        // create child process pcb
        let child = Arc::new(Self {
            pid,
            inner: unsafe {
                UPIntrFreeCell::new(ProcessControlBlockInner {
                    is_zombie: false,
                    memory_set,
                    abi,
                    program_break,
                    heap_limit,
                    mmap_base,
                    parent: Some(Arc::downgrade(self)),
                    children: Vec::new(),
                    exit_code: 0,
                    fd_table: new_fd_table,
                    signals: SignalFlags::empty(),
                    tasks: Vec::new(),
                    task_res_allocator: RecycleAllocator::new(),
                    mutex_list: Vec::new(),
                    semaphore_list: Vec::new(),
                    condvar_list: Vec::new(),
                })
            },
        });
        // add child
        parent.children.push(Arc::clone(&child));
        // create main thread of child process
        let task = Arc::new(TaskControlBlock::new(
            Arc::clone(&child),
            parent
                .get_task(0)
                .inner_exclusive_access()
                .res
                .as_ref()
                .unwrap()
                .ustack_base(),
            // here we do not allocate trap_cx or ustack again
            // but mention that we allocate a new kstack here
            false,
        ));
        // attach task to child process
        let mut child_inner = child.inner_exclusive_access();
        child_inner.tasks.push(Some(Arc::clone(&task)));
        drop(child_inner);
        // modify kstack_top in trap_cx of this thread
        let task_inner = task.inner_exclusive_access();
        let trap_cx = task_inner.get_trap_cx();
        trap_cx.kernel_sp = task.kstack.get_top();
        drop(task_inner);
        insert_into_pid2process(child.getpid(), Arc::clone(&child));
        // add this thread to scheduler
        add_task(task);
        child
    }

    pub fn getpid(&self) -> usize {
        self.pid.0
    }
}
