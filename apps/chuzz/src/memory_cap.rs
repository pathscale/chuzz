//! Process-wide backstop for native allocations outside guest heap accounting.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn start() {
    const CEILING: u64 = 12 << 30;
    let limit = match std::env::var_os("PROCESS_MEMORY_LIMIT_MIB") {
        None => CEILING,
        Some(value) => {
            value
                .to_str()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| (1..=12288).contains(v))
                .expect("PROCESS_MEMORY_LIMIT_MIB must be between 1 and 12288")
                << 20
        }
    };
    rusty_alloc::budget::set_reserve(0);
    rusty_alloc::budget::set(usize::try_from(limit).unwrap_or(usize::MAX));
    let check = move || {
        if footprint().is_none_or(|bytes| bytes >= limit) {
            // Avoid allocator, stderr locks and destructors under pressure.
            const MSG: &[u8] = b"Process memory cap reached or measurement failed\n";
            unsafe {
                libc::write(2, MSG.as_ptr().cast(), MSG.len());
                libc::_exit(78);
            }
        }
    };
    check();
    static MONITOR: std::sync::OnceLock<nagoya::runtime::Runtime> = std::sync::OnceLock::new();
    let runtime = MONITOR.get_or_init(|| nagoya::runtime::Runtime::new(1));
    drop(runtime.spawn(async move {
        loop {
            nagoya::time::sleep(std::time::Duration::from_millis(50)).await;
            check();
        }
    }));
}

#[cfg(target_os = "macos")]
fn footprint() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v0>::uninit();
    unsafe {
        if libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V0,
            info.as_mut_ptr().cast(),
        ) != 0
        {
            return None;
        }
        let info = info.assume_init();
        Some(info.ri_phys_footprint.max(info.ri_resident_size))
    }
}

#[cfg(target_os = "linux")]
fn footprint() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage>::uninit();
    unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, info.as_mut_ptr()) != 0 {
            return None;
        }
        u64::try_from(info.assume_init().ru_maxrss)
            .ok()?
            .checked_mul(1024)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn start() {}
