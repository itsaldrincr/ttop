//! The only `unsafe` in ttop-core: thin, checked wrappers over libc calls.
#![allow(unsafe_code)]

use std::ffi::CString;
use std::io;

/// Total and free bytes of the filesystem holding `path`.
// The statvfs field types differ by platform (u64 on Linux, narrower on macOS).
#[allow(clippy::useless_conversion)]
pub fn statvfs(path: &str) -> io::Result<(u64, u64)> {
    let c = CString::new(path).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `c` is NUL-terminated and `st` points to writable statvfs storage.
    let rc = unsafe { libc::statvfs(c.as_ptr(), st.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs returned 0, so it filled `st`.
    let st = unsafe { st.assume_init() };
    let frsize = u64::from(st.f_frsize);
    Ok((
        u64::from(st.f_blocks) * frsize,
        u64::from(st.f_bavail) * frsize,
    ))
}

/// CPU time (user + system) this process has used, in microseconds, and its peak RSS in bytes.
pub fn self_usage() -> (u64, u64) {
    let mut ru = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `ru` points to writable rusage storage; RUSAGE_SELF is always valid.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, ru.as_mut_ptr()) };
    if rc != 0 {
        return (0, 0);
    }
    // SAFETY: getrusage returned 0, so it filled `ru`.
    let ru = unsafe { ru.assume_init() };
    let us = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
    // ru_maxrss is KiB on Linux and bytes on macOS.
    let rss = if cfg!(target_os = "macos") {
        ru.ru_maxrss as u64
    } else {
        ru.ru_maxrss as u64 * 1024
    };
    (us(ru.ru_utime) + us(ru.ru_stime), rss)
}

/// Sends `signal` to `pid` as the calling user. Never elevates.
pub fn kill(pid: u32, signal: i32) -> io::Result<()> {
    let pid =
        libc::pid_t::try_from(pid).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    if pid <= 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    // SAFETY: kill takes plain integers; pid > 0 targets exactly one process.
    let rc = unsafe { libc::kill(pid, signal) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn clock_ticks_per_second() -> u64 {
    // SAFETY: sysconf takes a constant and has no memory effects.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 {
        v as u64
    } else {
        100
    }
}

pub fn page_size() -> u64 {
    // SAFETY: sysconf takes a constant and has no memory effects.
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 {
        v as u64
    } else {
        4096
    }
}

/// The short host name (`hostname -s`).
pub fn short_hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is writable for its full length, which we pass.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return "localhost".into();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let full = String::from_utf8_lossy(&buf[..end]);
    full.split('.').next().unwrap_or("localhost").to_string()
}

/// Effective uid of this process.
pub fn euid() -> u32 {
    // SAFETY: geteuid cannot fail and has no memory effects.
    unsafe { libc::geteuid() }
}

/// Restores the default SIGPIPE action, so a listing piped into `head` ends
/// quietly when the reader closes, as a C or Python tool does.
pub fn default_sigpipe() {
    // SAFETY: signal takes plain integers; SIG_DFL is a valid action for SIGPIPE.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// What the kernel's process table says about one process, from
/// `sysctl(KERN_PROC_PID)`: readable for every user's process without root,
/// zombies included, as `ps` reads it.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernProc {
    pub ppid: u32,
    pub uid: u32,
    /// Seconds since the epoch.
    pub start_s: u64,
    /// `p_stat`: SIDL, SRUN, SSLEEP, SSTOP or SZOMB.
    pub stat: u8,
}

/// Byte offsets into `struct kinfo_proc` (sys/sysctl.h), which the libc crate
/// does not define: `kp_proc.p_un.__p_starttime.tv_sec`, `kp_proc.p_stat`,
/// `kp_eproc.e_ucred.cr_uid` and `kp_eproc.e_ppid`. Checked against
/// `/bin/ps -axo pid,ppid,uid,etime` for all 1317 processes on an arm64 Mac.
#[cfg(target_os = "macos")]
mod kinfo {
    pub const SIZE: usize = 648;
    pub const START_SEC: usize = 0;
    pub const STAT: usize = 36;
    pub const UID: usize = 420;
    pub const PPID: usize = 560;
}

#[cfg(target_os = "macos")]
pub fn kern_proc(pid: u32) -> Option<KernProc> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = [0u8; kinfo::SIZE];
    let mut len = buf.len();
    // SAFETY: `mib` holds 4 ints; `buf` is writable for `len` bytes, which
    // sysctl reads and then sets to the bytes it wrote; no new value is set.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len != kinfo::SIZE {
        return None;
    }
    let u32_at = |at: usize| buf.get(at..at + 4)?.try_into().ok().map(u32::from_ne_bytes);
    let start = buf
        .get(kinfo::START_SEC..kinfo::START_SEC + 8)?
        .try_into()
        .ok()
        .map(i64::from_ne_bytes)?;
    Some(KernProc {
        ppid: u32_at(kinfo::PPID)?,
        uid: u32_at(kinfo::UID)?,
        start_s: u64::try_from(start).ok()?,
        stat: *buf.get(kinfo::STAT)?,
    })
}

/// How many of a process's threads are on a CPU now, or None when the
/// process is not ours to read (`PROC_PIDTASKINFO` needs the same user).
#[cfg(target_os = "macos")]
pub fn running_threads(pid: u32) -> Option<i32> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
    // SAFETY: `info` is writable proc_taskinfo storage of `size` bytes, the
    // size PROC_PIDTASKINFO fills.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: proc_pidinfo wrote all `size` bytes.
    Some(unsafe { info.assume_init() }.pti_numrunning)
}

/// The login name of `uid` from the user database, or None when it has none.
pub fn user_name(uid: u32) -> Option<String> {
    let mut pw = std::mem::MaybeUninit::<libc::passwd>::zeroed();
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `pw` is writable passwd storage, `buf` is writable for its
    // length, and `found` receives either null or a pointer to `pw`.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pw.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut found,
        )
    };
    if rc != 0 || found.is_null() {
        return None;
    }
    // SAFETY: getpwuid_r succeeded, so `found` points to `pw`, whose `pw_name`
    // is a NUL-terminated string inside `buf`, alive until this returns.
    let name = unsafe { std::ffi::CStr::from_ptr((*found).pw_name) };
    Some(name.to_string_lossy().into_owned())
}

/// Where the probe looks for the tools it runs, in order. Never the caller's
/// PATH: a privileged probe must not run a program its caller planted.
pub const SYSTEM_DIRS: [&str; 4] = [
    "/run/current-system/sw/bin",
    "/usr/bin",
    "/bin",
    "/usr/local/bin",
];

/// The absolute path of `name` in the first of `SYSTEM_DIRS` that has it,
/// by `is_program`.
pub fn resolve_tool(
    name: &str,
    is_program: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    if name.contains('/') {
        return None;
    }
    SYSTEM_DIRS
        .iter()
        .map(|d| std::path::Path::new(d).join(name))
        .find(|p| is_program(p))
}

/// `resolve_tool` against the file system: a regular file someone may execute.
pub fn system_tool(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    resolve_tool(name, |p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// Makes sure no capability this process holds reaches a program it runs:
/// clears the ambient set, then the inheritable set, and keeps the permitted
/// and effective sets. A capability wrapper (NixOS `security.wrappers`)
/// raises the ambient set, which every child would otherwise inherit.
/// Capabilities are per thread: call it before any thread starts, so every
/// thread and child inherits the cleared sets.
#[cfg(target_os = "linux")]
pub fn keep_capabilities_to_self() -> io::Result<()> {
    #[repr(C)]
    struct Header {
        version: u32,
        pid: libc::c_int,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Data {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }
    const VERSION_3: u32 = 0x2008_0522;
    // SAFETY: prctl takes plain integers; PR_CAP_AMBIENT_CLEAR_ALL needs no pointer.
    let rc = unsafe {
        libc::prctl(
            libc::PR_CAP_AMBIENT,
            libc::PR_CAP_AMBIENT_CLEAR_ALL,
            0,
            0,
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut header = Header {
        version: VERSION_3,
        pid: 0,
    };
    let mut data = [Data::default(); 2];
    // SAFETY: version 3 reads and writes two Data structs; both live here.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_capget,
            std::ptr::addr_of_mut!(header),
            data.as_mut_ptr(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    for d in &mut data {
        d.inheritable = 0;
    }
    // SAFETY: as above; capset only reads them.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_capset,
            std::ptr::addr_of_mut!(header),
            data.as_ptr(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A capability set from `/proc/<pid>/status` text, by its key (`CapAmb`).
pub fn capability_set(status: &str, key: &str) -> Option<u64> {
    status.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k == key).then(|| u64::from_str_radix(v.trim(), 16).ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn tools_resolve_from_system_dirs_in_order_never_from_path() {
        let has =
            |p: &Path| p == Path::new("/usr/bin/nvidia-smi") || p == Path::new("/bin/nvidia-smi");
        assert_eq!(
            resolve_tool("nvidia-smi", has),
            Some(PathBuf::from("/usr/bin/nvidia-smi"))
        );
        let nix = |p: &Path| p.starts_with("/run/current-system/sw/bin");
        assert_eq!(
            resolve_tool("nvidia-smi", nix),
            Some(PathBuf::from("/run/current-system/sw/bin/nvidia-smi"))
        );
        assert_eq!(resolve_tool("nvidia-smi", |_| false), None);
        assert_eq!(resolve_tool("../evil", |_| true), None);
        assert_eq!(resolve_tool("./nvidia-smi", |_| true), None);
    }

    #[test]
    fn capability_sets_parse_from_status() {
        let status = "Name:\tttop\nCapInh:\t0000000000000000\nCapAmb:\t0000000000080000\n";
        assert_eq!(capability_set(status, "CapInh"), Some(0));
        assert_eq!(capability_set(status, "CapAmb"), Some(1 << 19));
        assert_eq!(capability_set(status, "CapBnd"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn after_the_drop_no_capability_is_inheritable_or_ambient() {
        keep_capabilities_to_self().expect("capget and capset succeed");
        // Per thread: the test runs on its own thread, so read that thread's.
        let status = std::fs::read_to_string("/proc/thread-self/status").expect("status readable");
        let amb = capability_set(&status, "CapAmb");
        let inh = capability_set(&status, "CapInh");
        println!("after drop: CapAmb={amb:?} CapInh={inh:?}");
        assert_eq!((amb, inh), (Some(0), Some(0)));
    }
}
