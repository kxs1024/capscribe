//! Copies text to the Windows clipboard.

use std::ptr;

use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

/// False if another program is using the clipboard at the moment. `owner` is a window of this thread.
pub fn copy(owner: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    // SAFETY: the memory block is big enough. The clipboard owns it after a successful `SetClipboardData`.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, size_of_val(wide.as_slice()));
        let target = GlobalLock(memory).cast::<u16>();
        let mut copied = false;
        if !target.is_null() {
            ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
            GlobalUnlock(memory);
            copied = !SetClipboardData(u32::from(CF_UNICODETEXT), memory).is_null();
        }
        if !copied {
            GlobalFree(memory);
        }
        CloseClipboard();
        copied
    }
}
