//! Lets the bars move evenly when other programs keep the processor busy.

use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL,
};

/// Until it is dropped, the thread goes before the ordinary ones. Only for threads that have little to do.
pub struct Raised(());

impl Raised {
    pub fn new() -> Self {
        // SAFETY: a plain call for this thread. If it fails, the thread stays as it was.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
        Self(())
    }
}

impl Drop for Raised {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL) };
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Threading::GetThreadPriority;

    use super::*;

    #[test]
    fn ends_when_dropped() {
        // SAFETY: a plain call for this thread.
        let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let raised = Raised::new();
        assert_eq!(now(), THREAD_PRIORITY_ABOVE_NORMAL);
        drop(raised);
        assert_eq!(now(), THREAD_PRIORITY_NORMAL);
    }
}
