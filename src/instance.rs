//! Only one dictation program may run: all of them take Caps Lock for themselves.

use std::ptr;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::core::{PCWSTR, w};

#[derive(Debug, PartialEq, Eq)]
pub enum Running {
    This,
    /// “Диктатор”, which also uses Caps Lock.
    Original,
}

/// Holds the claim until dropped.
pub struct Instance {
    _own: Mutex,
    /// “Диктатор” checks the same name, so it will not start next to this program either.
    _original: Mutex,
}

pub fn claim() -> Result<Instance, Running> {
    Ok(Instance {
        _own: Mutex::create(w!("Local\\KxsoftCapscribe")).ok_or(Running::This)?,
        _original: Mutex::create(w!("Local\\TinyAsrCapsTest")).ok_or(Running::Original)?,
    })
}

struct Mutex(HANDLE);

impl Mutex {
    /// `None` if another program has it.
    fn create(name: PCWSTR) -> Option<Self> {
        // SAFETY: the name is a null-terminated string.
        let (mutex, error) = unsafe { (Self(CreateMutexW(ptr::null(), 0, name)), GetLastError()) };
        // Access is denied if that program runs as administrator and this one does not.
        (!matches!(error, ERROR_ALREADY_EXISTS | ERROR_ACCESS_DENIED)).then_some(mutex)
    }
}

impl Drop for Mutex {
    fn drop(&mut self) {
        // SAFETY: the handle is ours; closing a null one is harmless.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_free_again_after_drop() {
        let name = w!("Local\\KxsoftCapscribeTest");
        let first = Mutex::create(name);
        assert!(first.is_some());
        assert!(Mutex::create(name).is_none());
        drop(first);
        assert!(Mutex::create(name).is_some());
    }
}
