//! The licences of the program and of everything it contains. They ask to be given together with the program, and people
//! only get one file.

use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::{env, fs, ptr};

use flate2::read::GzDecoder;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::w;

/// `assets/licenses.txt`, which `examples/release.rs` writes.
static GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/licenses.txt.gz"));

fn text() -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    GzDecoder::new(GZ).read_to_end(&mut text)?;
    Ok(text)
}

/// Shows them in the program the user has for text files.
pub fn open() -> io::Result<()> {
    let path = env::temp_dir().join("Capscribe licenses.txt");
    fs::write(&path, text()?)?;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let result = unsafe { ShellExecuteW(ptr::null_mut(), w!("open"), path.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL) };
    // ShellExecuteW returns a value greater than 32 if it succeeds.
    if result as usize > 32 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_there() {
        let text = String::from_utf8(text().unwrap()).unwrap();
        let parts =
            ["GNU GENERAL PUBLIC LICENSE", "Apache License", "Silero Team", "tinyasr", "slint", "Taffy Authors", "W3C", "Chromium"];
        for part in parts {
            assert!(text.contains(part), "{part}");
        }
    }
}
