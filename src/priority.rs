//! Threads that must keep running while every core is busy.
//!
//! A control lease lasts 750 ms on a fast route and is renewed every 200 ms. The
//! renewal passes through capture, control, session, link and engine threads on
//! both computers. At normal priority a build or an export that fills the CPU can
//! delay that chain past its deadline, which ends control and drops the connection.
//!
//! Use [`spawn`] only for a thread on that path that spends its life waiting for
//! the next event. File, hashing, discovery and connection workers stay at normal
//! priority so that they cannot compete with input.

use std::io;
use std::thread::{Builder, JoinHandle};

/// Start a named thread at raised priority.
///
/// The priority is best effort: a refusal by the OS leaves the thread at normal
/// priority and is not an error.
pub fn spawn<T: Send + 'static>(
    name: impl Into<String>,
    f: impl FnOnce() -> T + Send + 'static,
) -> io::Result<JoinHandle<T>> {
    Builder::new().name(name.into()).spawn(move || {
        os::raise_current();
        f()
    })
}

#[cfg(windows)]
mod os {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };

    /// Two levels above normal, still below the realtime range.
    pub fn raise_current() {
        // SAFETY: the pseudo handle always names the calling thread.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    }

    #[cfg(test)]
    pub fn is_raised() -> bool {
        use windows_sys::Win32::System::Threading::GetThreadPriority;
        // SAFETY: as above.
        unsafe { GetThreadPriority(GetCurrentThread()) == THREAD_PRIORITY_HIGHEST }
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::{c_int, c_uint};

    /// `QOS_CLASS_USER_INTERACTIVE` in `<sys/qos.h>`.
    const USER_INTERACTIVE: c_uint = 0x21;

    // Part of libSystem, which every process links.
    extern "C" {
        fn pthread_set_qos_class_self_np(class: c_uint, relative_priority: c_int) -> c_int;
        #[cfg(test)]
        fn qos_class_self() -> c_uint;
    }

    pub fn raise_current() {
        // SAFETY: takes plain values and changes only the calling thread.
        unsafe { pthread_set_qos_class_self_np(USER_INTERACTIVE, 0) };
    }

    #[cfg(test)]
    pub fn is_raised() -> bool {
        // SAFETY: reads the class of the calling thread.
        unsafe { qos_class_self() == USER_INTERACTIVE }
    }
}

/// Linux lets a desktop process lower its priority but not raise it (`RLIMIT_NICE`
/// is 0 by default), so these threads rely on the scheduler, which favors threads
/// that sleep most of the time.
#[cfg(not(any(windows, target_os = "macos")))]
mod os {
    pub fn raise_current() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_keeps_its_name_and_result() {
        let thread = spawn("tetituts-test", || {
            std::thread::current().name().map(str::to_owned)
        });
        assert_eq!(
            thread.unwrap().join().unwrap().as_deref(),
            Some("tetituts-test")
        );
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn only_the_new_thread_is_raised() {
        // The main thread of a Mac process may already have the highest class.
        let caller = os::is_raised();
        // A worker started by a raised thread returns to normal priority.
        let (raised, worker) = spawn("tetituts-test", || {
            let worker = std::thread::spawn(os::is_raised).join().unwrap();
            (os::is_raised(), worker)
        })
        .unwrap()
        .join()
        .unwrap();
        assert!(raised);
        assert!(!worker);
        assert_eq!(os::is_raised(), caller);
    }
}
