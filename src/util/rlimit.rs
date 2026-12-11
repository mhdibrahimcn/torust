//! Raise the open-file soft limit at startup. Apps started from Finder/Dock
//! get 256, which caps peers (each one is a socket) long before peer_limit.

/// Most files we ask for; the hard limit (and on macOS kern.maxfilesperproc)
/// caps it further.
#[cfg(unix)]
const WANT: u64 = 65536;

/// Raise RLIMIT_NOFILE's soft limit toward the hard limit. Returns the soft
/// limit in force afterwards; None where there is no such limit.
// rlim_t is u64 on most unixes, not all.
#[allow(clippy::unnecessary_cast)]
pub fn raise_nofile() -> Option<u64> {
    #[cfg(unix)]
    {
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit/setrlimit only read and write `lim`.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) != 0 {
                return None;
            }
            let cur = lim.rlim_cur as u64;
            let mut want = WANT.min(lim.rlim_max as u64);
            if let Some(per_proc) = max_files_per_proc() {
                want = want.min(per_proc);
            }
            if want <= cur {
                return Some(cur);
            }
            let mut tries = vec![want];
            // Older macOS refuses anything above OPEN_MAX.
            #[cfg(target_os = "macos")]
            if want > 10240 {
                tries.push(10240);
            }
            for n in tries.into_iter().filter(|n| *n > cur) {
                lim.rlim_cur = n as libc::rlim_t;
                if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) == 0 {
                    tracing::info!("open-file limit raised from {cur} to {n}");
                    return Some(n);
                }
            }
            Some(cur)
        }
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn max_files_per_proc() -> Option<u64> {
    let mut v: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: sysctlbyname writes at most `len` bytes into `v`.
    let r = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&mut v as *mut libc::c_int).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0 && v > 0).then_some(v as u64)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn max_files_per_proc() -> Option<u64> {
    None
}

#[cfg(all(test, unix))]
#[allow(clippy::unnecessary_cast)]
mod tests {
    #[test]
    fn raise_never_lowers_and_stays_under_hard() {
        let mut before = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut before) };
        let now = super::raise_nofile().unwrap();
        assert!(now >= before.rlim_cur as u64);
        assert!(now <= before.rlim_max as u64);
        let mut after = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut after) };
        assert_eq!(after.rlim_cur as u64, now);
        // Idempotent.
        assert_eq!(super::raise_nofile(), Some(now));
    }
}
