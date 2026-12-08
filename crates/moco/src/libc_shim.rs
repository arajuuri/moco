//! Stand-ins for the C library functions that Rust 1.99's std (and `getrandom`) import but macOS 10.7 (Lion) lacks:
//! `getentropy` (10.12+), `clock_gettime` (10.12+), `CCRandomGenerateBytes` (10.10+), `fstatat$INODE64` (10.10+),
//! and `dirfd` (10.8+; issue #1, archive#100). Defining them in the binary makes the linker bind std's calls here
//! instead of importing them from libSystem, so dyld on Lion finds nothing missing. System libraries are not affected:
//! with two-level namespaces their own calls stay bound to libSystem.
//!
//! On newer macOS each function forwards to the system's own, looked up in libSystem on first use. On Lion it falls
//! back to `/dev/urandom`, `gettimeofday`/`mach_absolute_time`, `fcntl(F_GETPATH)` + `stat`/`lstat`, and
//! `DIR.__dd_fd`. The `nm -u` check in `scripts/check-macos-binary.sh` catches any further import a toolchain or
//! dependency update brings.
use libc::{c_int, c_void, clockid_t, size_t, timespec};
use std::sync::atomic::{AtomicUsize, Ordering};

const UNRESOLVED: usize = 0;
const MISSING: usize = 1;

/// The address of libSystem's `name` (NUL-terminated), cached in `cache`; None before 10.12.
fn system_fn(cache: &AtomicUsize, name: &[u8]) -> Option<usize> {
    let mut f = cache.load(Ordering::Relaxed);
    if f == UNRESOLVED {
        // Look in libSystem and what it re-exports, not the global namespace: there the first match is our own definition.
        let lib = unsafe { libc::dlopen(b"/usr/lib/libSystem.B.dylib\0".as_ptr().cast(), libc::RTLD_LAZY | libc::RTLD_NOLOAD) };
        let p = if lib.is_null() { std::ptr::null_mut() } else { unsafe { libc::dlsym(lib, name.as_ptr().cast()) } };
        f = if p.is_null() { MISSING } else { p as usize };
        cache.store(f, Ordering::Relaxed);
    }
    (f != MISSING).then_some(f)
}

fn set_errno(e: c_int) {
    unsafe { *libc::__error() = e };
}

/// # Safety
/// `buf` must be valid for writes of `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn getentropy(buf: *mut c_void, len: size_t) -> c_int {
    static SYS: AtomicUsize = AtomicUsize::new(UNRESOLVED);
    match system_fn(&SYS, b"getentropy\0") {
        Some(f) => std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, size_t) -> c_int>(f)(buf, len),
        None => fallback_getentropy(buf, len),
    }
}

/// `getentropy` from `/dev/urandom`, with the system call's 256-byte limit.
unsafe fn fallback_getentropy(buf: *mut c_void, len: size_t) -> c_int {
    if len > 256 {
        set_errno(libc::EIO);
        return -1;
    }
    fallback_urandom(buf, len)
}

/// Fill `buf[..len]` from `/dev/urandom`. Returns 0 on success or -1 with `errno` set.
unsafe fn fallback_urandom(buf: *mut c_void, len: size_t) -> c_int {
    let fd = libc::open(b"/dev/urandom\0".as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
    if fd < 0 {
        return -1;
    }
    let (mut p, mut left) = (buf.cast::<u8>(), len);
    while left > 0 {
        let n = libc::read(fd, p.cast(), left);
        if n < 0 && *libc::__error() == libc::EINTR {
            continue;
        }
        if n <= 0 {
            let e = if n == 0 { libc::EIO } else { *libc::__error() };
            libc::close(fd);
            set_errno(e);
            return -1;
        }
        p = p.add(n as usize);
        left -= n as usize;
    }
    libc::close(fd);
    0
}

const K_CC_SUCCESS: c_int = 0;
const K_CC_RNG_FAILURE: c_int = -4307;

/// # Safety
/// `bytes` must be valid for writes of `count` bytes.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "C" fn CCRandomGenerateBytes(bytes: *mut c_void, count: size_t) -> c_int {
    static SYS: AtomicUsize = AtomicUsize::new(UNRESOLVED);
    match system_fn(&SYS, b"CCRandomGenerateBytes\0") {
        Some(f) => std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, size_t) -> c_int>(f)(bytes, count),
        None => fallback_cc_random_generate_bytes(bytes, count),
    }
}

unsafe fn fallback_cc_random_generate_bytes(bytes: *mut c_void, count: size_t) -> c_int {
    if fallback_urandom(bytes, count) == 0 { K_CC_SUCCESS } else { K_CC_RNG_FAILURE }
}

/// # Safety
/// `dirp` must be a valid `DIR *` returned by `opendir` (or null, which returns -1 with `EINVAL`).
#[no_mangle]
pub unsafe extern "C" fn dirfd(dirp: *mut libc::DIR) -> c_int {
    static SYS: AtomicUsize = AtomicUsize::new(UNRESOLVED);
    match system_fn(&SYS, b"dirfd\0") {
        Some(f) => std::mem::transmute::<usize, unsafe extern "C" fn(*mut libc::DIR) -> c_int>(f)(dirp),
        None => fallback_dirfd(dirp),
    }
}

/// First field of macOS `DIR` (`dirent.h`) is `int __dd_fd`.
#[repr(C)]
struct Dir {
    dd_fd: c_int,
}

unsafe fn fallback_dirfd(dirp: *mut libc::DIR) -> c_int {
    if dirp.is_null() {
        set_errno(libc::EINVAL);
        return -1;
    }
    (*dirp.cast::<Dir>()).dd_fd
}

/// # Safety
/// `path` must be a valid NUL-terminated C string and `buf` must be valid for writes of `libc::stat`.
#[export_name = "fstatat$INODE64"]
pub unsafe extern "C" fn fstatat_inode64(
    fd: c_int,
    path: *const libc::c_char,
    buf: *mut libc::stat,
    flag: c_int,
) -> c_int {
    static SYS: AtomicUsize = AtomicUsize::new(UNRESOLVED);
    match system_fn(&SYS, b"fstatat$INODE64\0") {
        Some(f) => std::mem::transmute::<
            usize,
            unsafe extern "C" fn(c_int, *const libc::c_char, *mut libc::stat, c_int) -> c_int,
        >(f)(fd, path, buf, flag),
        None => fallback_fstatat(fd, path, buf, flag),
    }
}

unsafe fn fallback_fstatat(
    fd: c_int,
    path: *const libc::c_char,
    buf: *mut libc::stat,
    flag: c_int,
) -> c_int {
    if path.is_null() || buf.is_null() {
        set_errno(libc::EFAULT);
        return -1;
    }
    if (flag & !libc::AT_SYMLINK_NOFOLLOW) != 0 {
        set_errno(libc::EINVAL);
        return -1;
    }
    let nofollow = (flag & libc::AT_SYMLINK_NOFOLLOW) != 0;
    let do_stat = |p: *const libc::c_char| {
        if nofollow { libc::lstat(p, buf) } else { libc::stat(p, buf) }
    };
    let path_bytes = std::ffi::CStr::from_ptr(path).to_bytes();
    if path_bytes.first() == Some(&b'/') || fd == libc::AT_FDCWD {
        return do_stat(path);
    }
    let mut dir_buf = [0u8; libc::PATH_MAX as usize];
    if libc::fcntl(fd, libc::F_GETPATH, dir_buf.as_mut_ptr()) < 0 {
        return -1;
    }
    let dir_len = dir_buf.iter().position(|&b| b == 0).unwrap_or(dir_buf.len());
    if dir_len + 1 + path_bytes.len() + 1 > dir_buf.len() {
        set_errno(libc::ENAMETOOLONG);
        return -1;
    }
    dir_buf[dir_len] = b'/';
    dir_buf[dir_len + 1..dir_len + 1 + path_bytes.len()].copy_from_slice(path_bytes);
    dir_buf[dir_len + 1 + path_bytes.len()] = 0;
    do_stat(dir_buf.as_ptr().cast())
}

/// # Safety
/// `ts` must be valid for a write of one `timespec`.
#[no_mangle]
pub unsafe extern "C" fn clock_gettime(clock: clockid_t, ts: *mut timespec) -> c_int {
    static SYS: AtomicUsize = AtomicUsize::new(UNRESOLVED);
    match system_fn(&SYS, b"clock_gettime\0") {
        Some(f) => std::mem::transmute::<usize, unsafe extern "C" fn(clockid_t, *mut timespec) -> c_int>(f)(clock, ts),
        None => fallback_clock_gettime(clock, ts),
    }
}

/// `clock_gettime` for the clocks std uses (`CLOCK_REALTIME` for `SystemTime`, `CLOCK_UPTIME_RAW` for `Instant`) and
/// their relatives. The monotonic clocks all read `mach_absolute_time`, which stops during sleep; on 10.12+
/// `CLOCK_MONOTONIC` counts sleep, but nothing in moco relies on that.
#[allow(deprecated)] // libc's mach_* items point to the mach2 crate; the functions themselves are fine
unsafe fn fallback_clock_gettime(clock: clockid_t, ts: *mut timespec) -> c_int {
    match clock {
        libc::CLOCK_REALTIME => {
            let mut tv = libc::timeval { tv_sec: 0, tv_usec: 0 };
            if libc::gettimeofday(&mut tv, std::ptr::null_mut()) != 0 {
                return -1;
            }
            *ts = timespec { tv_sec: tv.tv_sec, tv_nsec: tv.tv_usec as libc::c_long * 1000 };
            0
        }
        libc::CLOCK_MONOTONIC_RAW | libc::CLOCK_MONOTONIC_RAW_APPROX | libc::CLOCK_MONOTONIC | libc::CLOCK_UPTIME_RAW | libc::CLOCK_UPTIME_RAW_APPROX => {
            static TIMEBASE: AtomicUsize = AtomicUsize::new(0); // numer << 32 | denom
            let mut tb = TIMEBASE.load(Ordering::Relaxed);
            if tb == 0 {
                let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
                libc::mach_timebase_info(&mut info);
                tb = (info.numer as usize) << 32 | info.denom as usize;
                TIMEBASE.store(tb, Ordering::Relaxed);
            }
            let ns = libc::mach_absolute_time() as u128 * (tb >> 32) as u128 / (tb & 0xffff_ffff) as u128;
            *ts = timespec { tv_sec: (ns / 1_000_000_000) as libc::time_t, tv_nsec: (ns % 1_000_000_000) as libc::c_long };
            0
        }
        _ => {
            set_errno(libc::EINVAL);
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now(clock: clockid_t, f: unsafe fn(clockid_t, *mut timespec) -> c_int) -> i128 {
        let mut ts = timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(unsafe { f(clock, &mut ts) }, 0, "clock {clock}");
        assert!((0..1_000_000_000).contains(&ts.tv_nsec));
        ts.tv_sec as i128 * 1_000_000_000 + ts.tv_nsec as i128
    }

    unsafe fn exported(clock: clockid_t, ts: *mut timespec) -> c_int {
        clock_gettime(clock, ts)
    }

    #[test]
    fn fallback_clocks_agree_with_the_exported_ones() {
        let ms = 1_000_000;
        let (sys, ours) = (now(libc::CLOCK_REALTIME, exported), now(libc::CLOCK_REALTIME, fallback_clock_gettime));
        assert!((ours - sys).abs() < 100 * ms, "realtime {sys} vs {ours}");
        // mach_absolute_time is what CLOCK_UPTIME_RAW reads, so the two agree closely.
        let (sys, ours) = (now(libc::CLOCK_UPTIME_RAW, exported), now(libc::CLOCK_UPTIME_RAW, fallback_clock_gettime));
        assert!((ours - sys).abs() < 100 * ms, "uptime {sys} vs {ours}");
        let a = now(libc::CLOCK_MONOTONIC_RAW, fallback_clock_gettime);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let b = now(libc::CLOCK_MONOTONIC_RAW, fallback_clock_gettime);
        assert!(b - a >= 20 * ms, "monotonic moves forward: {a} {b}");
        let mut ts = timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(unsafe { fallback_clock_gettime(12345, &mut ts) }, -1, "unknown clocks are refused");
    }

    #[test]
    fn fallback_entropy_fills_the_buffer_and_keeps_the_limit() {
        let mut a = [0u8; 256];
        let mut b = [0u8; 256];
        assert_eq!(unsafe { fallback_getentropy(a.as_mut_ptr().cast(), a.len()) }, 0);
        assert_eq!(unsafe { fallback_getentropy(b.as_mut_ptr().cast(), b.len()) }, 0);
        assert!(a != b && a != [0; 256]);
        let mut big = [0u8; 257];
        assert_eq!(unsafe { fallback_getentropy(big.as_mut_ptr().cast(), big.len()) }, -1);
        assert_eq!(unsafe { getentropy(a.as_mut_ptr().cast(), 16) }, 0, "the exported function works too");
    }

    #[test]
    fn fallback_cc_random_fills_beyond_getentropy_limit() {
        let mut a = [0u8; 300];
        let mut b = [0u8; 300];
        assert_eq!(unsafe { fallback_cc_random_generate_bytes(a.as_mut_ptr().cast(), a.len()) }, K_CC_SUCCESS);
        assert_eq!(unsafe { fallback_cc_random_generate_bytes(b.as_mut_ptr().cast(), b.len()) }, K_CC_SUCCESS);
        assert!(a != b && a != [0; 300]);
        assert_eq!(unsafe { CCRandomGenerateBytes(a.as_mut_ptr().cast(), 32) }, K_CC_SUCCESS);
    }

    #[test]
    fn fallback_dirfd_matches_system_dirfd() {
        let dir = unsafe { libc::opendir(b"/tmp\0".as_ptr().cast()) };
        assert!(!dir.is_null());
        let sys = unsafe { dirfd(dir) };
        let ours = unsafe { fallback_dirfd(dir) };
        assert!(sys >= 0 && ours == sys, "dirfd {sys} vs {ours}");
        unsafe { libc::closedir(dir) };
        assert_eq!(unsafe { fallback_dirfd(std::ptr::null_mut()) }, -1);
    }

    #[test]
    fn fallback_fstatat_matches_system_fstatat() {
        let fd = unsafe { libc::open(b"/\0".as_ptr().cast(), libc::O_RDONLY) };
        assert!(fd >= 0);
        let mut sys: libc::stat = unsafe { std::mem::zeroed() };
        let mut ours: libc::stat = unsafe { std::mem::zeroed() };
        let rel = b"tmp\0".as_ptr().cast();
        assert_eq!(unsafe { fstatat_inode64(fd, rel, &mut sys, libc::AT_SYMLINK_NOFOLLOW) }, 0);
        assert_eq!(unsafe { fallback_fstatat(fd, rel, &mut ours, libc::AT_SYMLINK_NOFOLLOW) }, 0);
        assert_eq!((ours.st_dev, ours.st_ino, ours.st_mode), (sys.st_dev, sys.st_ino, sys.st_mode));
        assert_eq!(unsafe { fallback_fstatat(libc::AT_FDCWD, b"/tmp\0".as_ptr().cast(), &mut ours, 0) }, 0);
        assert_eq!(unsafe { fallback_fstatat(fd, rel, &mut ours, 12345) }, -1);
        unsafe { libc::close(fd) };
    }
}
