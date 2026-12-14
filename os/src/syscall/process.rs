use crate::fs::{OpenFlags, open_file};
use crate::mm::{translated_ref, translated_refmut, translated_str};
use crate::task::{
    Abi, SignalFlags, current_process, current_task, current_user_token, exit_current_and_run_next,
    pid2process, suspend_current_and_run_next,
};
use crate::timer::get_time_ms;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

const ENOENT: isize = 2;

pub fn sys_exit(exit_code: i32) -> ! {
    exit_current_and_run_next(exit_code);
    panic!("Unreachable in sys_exit!");
}

pub fn sys_yield() -> isize {
    suspend_current_and_run_next();
    0
}

pub fn sys_get_time() -> isize {
    get_time_ms() as isize
}

pub fn sys_getpid() -> isize {
    current_task().unwrap().process.upgrade().unwrap().getpid() as isize
}

pub fn sys_fork() -> isize {
    let current_process = current_process();
    let new_process = current_process.fork();
    let new_pid = new_process.getpid();
    // modify trap context of new_task, because it returns immediately after switching
    let new_process_inner = new_process.inner_exclusive_access();
    let task = new_process_inner.tasks[0].as_ref().unwrap();
    let trap_cx = task.inner_exclusive_access().get_trap_cx();
    // we do not have to move to next instruction since we have done it before
    // for child process, fork returns 0
    trap_cx.x[10] = 0;
    new_pid as isize
}

fn read_string_array(token: usize, mut array: *const usize) -> Vec<String> {
    let mut result = Vec::new();
    if array.is_null() {
        return result;
    }
    loop {
        let arg_str_ptr = *translated_ref(token, array);
        if arg_str_ptr == 0 {
            break;
        }
        result.push(translated_str(token, arg_str_ptr as *const u8));
        unsafe {
            array = array.add(1);
        }
    }
    result
}

fn do_exec(
    path: *const u8,
    args: *const usize,
    envp: *const usize,
    abi_override: Option<Abi>,
) -> isize {
    let token = current_user_token();
    let path = translated_str(token, path);
    let args_vec = read_string_array(token, args);
    let envp_vec = read_string_array(token, envp);
    let abi = abi_override.unwrap_or_else(|| {
        if linux_abi_requested(path.as_str()) {
            Abi::Linux
        } else {
            Abi::RCore
        }
    });
    if let Some(app_inode) = open_file(path.as_str(), OpenFlags::RDONLY) {
        let all_data = app_inode.read_all();
        let process = current_process();
        let argc = args_vec.len();
        process.exec(all_data.as_slice(), args_vec, envp_vec, abi);
        // return argc because cx.x[10] will be covered with it later
        if abi == Abi::Linux { 0 } else { argc as isize }
    } else {
        if abi == Abi::Linux { -ENOENT } else { -1 }
    }
}

pub fn sys_exec(path: *const u8, args: *const usize) -> isize {
    do_exec(path, args, core::ptr::null(), None)
}

pub fn sys_execve(path: *const u8, argv: *const usize, envp: *const usize) -> isize {
    do_exec(path, argv, envp, Some(Abi::Linux))
}

/// The image packer writes a small `.linux-abi` manifest listing programs
/// that must be started with the Linux convention.  The Linux binary itself
/// is not modified; the manifest is the prototype's binfmt registration.
fn linux_abi_requested(path: &str) -> bool {
    open_file(".linux-abi", OpenFlags::RDONLY)
        .map(|inode| {
            let data = inode.read_all();
            core::str::from_utf8(&data)
                .map(|text| text.lines().any(|line| line.trim() == path))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// If there is not a child process whose pid is same as given, return -1.
/// Else if there is a child process but it is still running, return -2.
pub fn sys_waitpid(pid: isize, exit_code_ptr: *mut i32) -> isize {
    let process = current_process();
    // find a child process

    let mut inner = process.inner_exclusive_access();
    if !inner
        .children
        .iter()
        .any(|p| pid == -1 || pid as usize == p.getpid())
    {
        return -1;
        // ---- release current PCB
    }
    let pair = inner.children.iter().enumerate().find(|(_, p)| {
        // ++++ temporarily access child PCB exclusively
        p.inner_exclusive_access().is_zombie && (pid == -1 || pid as usize == p.getpid())
        // ++++ release child PCB
    });
    if let Some((idx, _)) = pair {
        let child = inner.children.remove(idx);
        // confirm that child will be deallocated after being removed from children list
        assert_eq!(Arc::strong_count(&child), 1);
        let found_pid = child.getpid();
        // ++++ temporarily access child PCB exclusively
        let exit_code = child.inner_exclusive_access().exit_code;
        // ++++ release child PCB
        *translated_refmut(inner.memory_set.token(), exit_code_ptr) = exit_code;
        found_pid as isize
    } else {
        -2
    }
    // ---- release current PCB automatically
}

pub fn sys_kill(pid: usize, signal: u32) -> isize {
    if let Some(process) = pid2process(pid) {
        if let Some(flag) = SignalFlags::from_bits(signal) {
            process.inner_exclusive_access().signals |= flag;
            0
        } else {
            -1
        }
    } else {
        -1
    }
}
