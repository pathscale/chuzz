//! macOS process counters for the Bun QA runners.
use std::mem::MaybeUninit;

fn usage(pid: i32) -> Option<libc::rusage_info_v4> {
    let mut data = MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: the version selects the exact output type. Only success initializes it.
    unsafe {
        if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, data.as_mut_ptr().cast()) != 0 {
            return None;
        }
        Some(data.assume_init())
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn instructions(pid: i32) -> u64 {
    usage(pid).map_or(0, |u| u.ri_instructions)
}

/// Write PID, instructions, physical footprint and CPU nanoseconds per process.
///
/// # Safety
/// The caller must provide exclusive writable storage for capacity * 4 u64 values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn snapshot_with_cpu(root: i32, out: *mut u64, capacity: i32) -> i32 {
    const PROC_PPID_ONLY: u32 = 6;
    if out.is_null() || capacity <= 0 || root <= 0 {
        return -1;
    }
    let mut scale = mach2::mach_time::mach_timebase_info { numer: 0, denom: 0 };
    if unsafe { mach2::mach_time::mach_timebase_info(&mut scale) } != 0 || scale.denom == 0 {
        return -1;
    }
    let mut ids = [0i32; 512];
    ids[0] = root;
    let (mut cursor, mut len, mut count) = (0, 1, 0);
    while cursor < len {
        let pid = ids[cursor];
        cursor += 1;
        let mut children = [0i32; 512];
        let bytes = size_of_val(&children) as i32;
        // SAFETY: proc_listpids receives the array size in bytes.
        let used = unsafe {
            libc::proc_listpids(
                PROC_PPID_ONLY,
                pid as u32,
                children.as_mut_ptr().cast(),
                bytes,
            )
        };
        if used < 0 || used >= bytes {
            return -1;
        }
        let n = used as usize / size_of::<i32>();
        if len + n > ids.len() {
            return -1;
        }
        ids[len..len + n].copy_from_slice(&children[..n]);
        len += n;
        let Some(u) = usage(pid) else { continue };
        if count >= capacity {
            return -1;
        }
        let ticks = u.ri_user_time as u128 + u.ri_system_time as u128;
        let ns = ticks * scale.numer as u128 / scale.denom as u128;
        let row = [
            pid as u64,
            u.ri_instructions,
            u.ri_phys_footprint,
            ns as u64,
        ];
        // SAFETY: count is within caller-provided capacity and the row is local.
        unsafe {
            out.add(count as usize * 4)
                .copy_from_nonoverlapping(row.as_ptr(), 4)
        };
        count += 1;
    }
    count
}
