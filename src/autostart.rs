//! Starting together with Windows.
//!
//! The state lives only in the registry, not in the settings file, so the two cannot disagree. There is one entry per
//! user: any copy of the program sees it, takes it over or removes it.

use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE, WIN32_ERROR,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows_sys::core::{PCWSTR, w};

const ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion";
const VALUE: PCWSTR = w!("Capscribe");
/// The entry of “Диктатор”. The two programs cannot run together, see [`crate::instance`].
const ORIGINAL: PCWSTR = w!("Diktator");

/// Whether Windows will start the program, this copy or another one.
pub fn is_on() -> io::Result<bool> {
    Entry::new(ROOT).is_on()
}

/// Turning it on makes Windows start this very copy, also if it was turned off in Task Manager.
pub fn set(on: bool) -> io::Result<()> {
    let entry = Entry::new(ROOT);
    if on { entry.turn_on(&std::env::current_exe()?) } else { entry.turn_off() }
}

/// For the first start of the program: it is meant to be always there. An entry that exists stays as it is, also if it was
/// turned off in Task Manager. Nothing is done if Windows already starts the original.
pub fn set_up() -> io::Result<()> {
    Entry::new(ROOT).set_up(&std::env::current_exe()?)
}

/// If Windows starts the program, from now on it starts this copy: the last one that was run is the one in use. A copy
/// run right from an archive is in the folder for temporary files and will not stay there, so it only takes the place of
/// one that is gone.
pub fn take_over() -> io::Result<()> {
    Entry::new(ROOT).take_over(&std::env::current_exe()?)
}

struct Entry {
    run: Vec<u16>,
    /// Task Manager leaves the entry in `Run` and marks it as disabled here.
    approved: Vec<u16>,
}

impl Entry {
    fn new(root: &str) -> Self {
        Self {
            run: wide(&format!(r"{root}\Run")),
            approved: wide(&format!(r"{root}\Explorer\StartupApproved\Run")),
        }
    }

    fn is_on(&self) -> io::Result<bool> {
        self.starts(VALUE)
    }

    fn starts(&self, name: PCWSTR) -> io::Result<bool> {
        // SAFETY: the strings are null-terminated. Only asks whether the value exists.
        let error = unsafe {
            let (none, no_size) = (ptr::null_mut(), ptr::null_mut());
            RegGetValueW(HKEY_CURRENT_USER, self.run.as_ptr(), name, RRF_RT_ANY, ptr::null_mut(), none, no_size)
        };
        Ok(exists(error)? && !self.is_blocked(name)?)
    }

    /// An odd first byte means "disabled".
    fn is_blocked(&self, name: PCWSTR) -> io::Result<bool> {
        let mut state = [0u8; 64];
        let mut size = state.len() as u32;
        // SAFETY: the strings are null-terminated, the buffer comes with its size.
        let error = unsafe {
            let (kind, buffer) = (ptr::null_mut(), state.as_mut_ptr().cast());
            RegGetValueW(HKEY_CURRENT_USER, self.approved.as_ptr(), name, RRF_RT_REG_BINARY, kind, buffer, &mut size)
        };
        Ok(error != ERROR_UNSUPPORTED_TYPE && exists(error)? && state[0] & 1 != 0)
    }

    fn set_up(&self, exe: &Path) -> io::Result<()> {
        if self.is_on()? || self.is_blocked(VALUE)? || self.starts(ORIGINAL)? { Ok(()) } else { self.turn_on(exe) }
    }

    fn take_over(&self, exe: &Path) -> io::Result<()> {
        if self.is_on()?
            && let Some(old) = self.program()?
            && old != exe
            && (!is_temporary(exe) || !old.try_exists()?)
        {
            self.turn_on(exe)?;
        }
        Ok(())
    }

    /// `None` if the entry was not written by this program.
    fn program(&self) -> io::Result<Option<PathBuf>> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        // SAFETY: the strings are null-terminated, the buffer comes with its size.
        check(unsafe {
            let (kind, buffer) = (ptr::null_mut(), text.as_mut_ptr().cast());
            RegGetValueW(HKEY_CURRENT_USER, self.run.as_ptr(), VALUE, RRF_RT_REG_SZ, kind, buffer, &mut size)
        })?;
        let command = String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]);
        Ok(command.strip_prefix('"').and_then(|command| command.strip_suffix('"')).map(PathBuf::from))
    }

    fn turn_on(&self, exe: &Path) -> io::Result<()> {
        let command = wide(&format!("\"{}\"", exe.display()));
        let size = size_of_val(command.as_slice()) as u32;
        // SAFETY: the strings are null-terminated, the data comes with its size. Creates the key if there is none.
        check(unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, self.run.as_ptr(), VALUE, REG_SZ, command.as_ptr().cast(), size)
        })?;
        delete(&self.approved)
    }

    fn turn_off(&self) -> io::Result<()> {
        delete(&self.run)
    }
}

fn is_temporary(file: &Path) -> bool {
    // The same folder can be written in several ways.
    let folder = std::env::temp_dir().canonicalize();
    file.canonicalize().is_ok_and(|file| folder.is_ok_and(|folder| file.starts_with(folder)))
}

fn delete(key: &[u16]) -> io::Result<()> {
    // SAFETY: the strings are null-terminated.
    exists(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), VALUE) }).map(drop)
}

fn exists(error: WIN32_ERROR) -> io::Result<bool> {
    if matches!(error, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) { Ok(false) } else { check(error).map(|()| true) }
}

fn check(error: WIN32_ERROR) -> io::Result<()> {
    if error == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(error as i32)) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

    use super::*;

    /// A throwaway key: the test must never touch the real entry.
    struct Key(String);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the string is null-terminated.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
        }
    }

    /// What Task Manager writes.
    fn mark(entry: &Entry, first: u8) {
        let mut state = [0u8; 12];
        state[0] = first;
        // SAFETY: the strings are null-terminated, the data comes with its size.
        check(unsafe {
            let (key, data) = (entry.approved.as_ptr(), state.as_ptr().cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, key, VALUE, REG_BINARY, data, state.len() as u32)
        })
        .unwrap();
    }

    #[test]
    fn follows_the_registry() {
        let key = Key(format!(r"Software\CapscribeTest-{}", std::process::id()));
        let entry = Entry::new(&key.0);
        assert!(!entry.is_on().unwrap());
        entry.turn_off().unwrap();
        assert!(!entry.is_on().unwrap());

        entry.turn_on(Path::new(r"C:\Мои программы\capscribe.exe")).unwrap();
        assert!(entry.is_on().unwrap());
        assert_eq!(entry.program().unwrap().unwrap(), Path::new(r"C:\Мои программы\capscribe.exe"));

        entry.turn_on(Path::new(r"D:\capscribe.exe")).unwrap();
        assert_eq!(entry.program().unwrap().unwrap(), Path::new(r"D:\capscribe.exe"));

        mark(&entry, 2);
        assert!(entry.is_on().unwrap());
        mark(&entry, 3);
        assert!(!entry.is_on().unwrap());
        entry.turn_on(Path::new(r"D:\capscribe.exe")).unwrap();
        assert!(entry.is_on().unwrap());

        entry.turn_off().unwrap();
        assert!(!entry.is_on().unwrap());
    }

    #[test]
    fn is_set_up_only_without_an_entry() {
        let key = Key(format!(r"Software\CapscribeTest-first-{}", std::process::id()));
        let entry = Entry::new(&key.0);
        let (first, second) = (Path::new(r"C:\first.exe"), Path::new(r"C:\second.exe"));
        entry.set_up(first).unwrap();
        assert!(entry.is_on().unwrap());
        entry.set_up(second).unwrap();
        assert_eq!(entry.program().unwrap().unwrap(), first);

        mark(&entry, 3);
        entry.set_up(second).unwrap();
        assert!(!entry.is_on().unwrap());
        assert_eq!(entry.program().unwrap().unwrap(), first);
    }

    #[test]
    fn is_not_set_up_next_to_the_original() {
        let key = Key(format!(r"Software\CapscribeTest-original-{}", std::process::id()));
        let entry = Entry::new(&key.0);
        let command = wide(r#""C:\Diktator.exe""#);
        let size = size_of_val(command.as_slice()) as u32;
        // SAFETY: the strings are null-terminated, the data comes with its size.
        check(unsafe {
            let (key, data) = (entry.run.as_ptr(), command.as_ptr().cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, key, ORIGINAL, REG_SZ, data, size)
        })
        .unwrap();
        entry.set_up(Path::new(r"C:\capscribe.exe")).unwrap();
        assert!(!entry.is_on().unwrap());
    }

    #[test]
    fn belongs_to_the_last_copy_that_was_run() {
        let key = Key(format!(r"Software\CapscribeTest-last-{}", std::process::id()));
        let entry = Entry::new(&key.0);
        let (first, second) = (Path::new(r"C:\first.exe"), Path::new(r"C:\second.exe"));
        let program = || entry.program().unwrap().unwrap();

        entry.take_over(first).unwrap();
        assert!(!entry.is_on().unwrap());

        entry.turn_on(first).unwrap();
        mark(&entry, 3);
        entry.take_over(second).unwrap();
        assert!(!entry.is_on().unwrap()); // turned off in Task Manager
        assert_eq!(program(), first);

        mark(&entry, 2);
        entry.take_over(second).unwrap();
        assert!(entry.is_on().unwrap());
        assert_eq!(program(), second);

        // Run right from an archive.
        let folder = std::env::temp_dir().join(format!("CapscribeTest-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let unpacked = folder.join("capscribe.exe");
        std::fs::write(&unpacked, "").unwrap();
        let here = std::env::current_exe().unwrap();
        entry.turn_on(&here).unwrap();
        entry.take_over(&unpacked).unwrap();
        let next_to_another = program();
        entry.turn_on(&here.with_file_name("gone.exe")).unwrap();
        entry.take_over(&unpacked).unwrap();
        std::fs::remove_file(&unpacked).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(next_to_another, here);
        assert_eq!(program(), unpacked);
    }
}
