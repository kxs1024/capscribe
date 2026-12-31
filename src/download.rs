//! Gets a file from the internet with the means of Windows, so that its proxy and certificates apply.

use std::ffi::c_void;
use std::io;
use std::ptr;

use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_CONNECTION_ERROR,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::core::w;

/// For each step: finding the server, connecting, sending, and every wait for the next piece.
const TIMEOUT_MS: i32 = 20_000;
const PIECE: usize = 64 * 1024;

#[derive(Debug)]
pub enum Error {
    /// The connection could not be made or was lost.
    Network(io::Error),
    /// The answer of the server, like 404.
    Status(u32),
    /// Not the file that was expected.
    Damaged,
    /// The file could not be written.
    Save(io::Error),
    /// `progress` has said so.
    Cancelled,
}

/// The file must have exactly this content.
pub struct Expected<'a> {
    pub size: usize,
    /// SHA-256 in hexadecimal.
    pub hash: &'a str,
}

pub struct Server<'a> {
    pub name: &'a str,
    pub port: u16,
    /// Only tests do without.
    pub https: bool,
}

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Result<Self, Error> {
        if handle.is_null() { Err(network()) } else { Ok(Self(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and nothing uses it any more.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn network() -> Error {
    Error::Network(io::Error::last_os_error())
}

fn check(result: i32) -> Result<(), Error> {
    if result == 0 { Err(network()) } else { Ok(()) }
}

/// Blocks until the file is complete. `progress` gets the number of bytes so far and returns whether to go on.
pub fn fetch(
    server: &Server,
    path: &str,
    expected: &Expected,
    progress: impl FnMut(usize) -> bool,
) -> Result<Vec<u8>, Error> {
    let file = get(server, path, expected.size, progress)?;
    if file.len() < expected.size {
        // Windows does not tell a lost connection from the end of the file.
        return Err(Error::Network(io::Error::from_raw_os_error(ERROR_WINHTTP_CONNECTION_ERROR as i32)));
    }
    if sha256(&file) == expected.hash { Ok(file) } else { Err(Error::Damaged) }
}

/// The same for a file that is not known in advance. It may be incomplete, but not longer than `max`.
pub fn get(
    server: &Server,
    path: &str,
    max: usize,
    mut progress: impl FnMut(usize) -> bool,
) -> Result<Vec<u8>, Error> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let (name, path) = (wide(server.name), wide(path));
    let mut file = Vec::with_capacity(max);
    // SAFETY: the strings are null-terminated, the buffers are as long as the calls are told, and the handles are
    // closed in the reverse order.
    unsafe {
        let agent = w!("Capscribe");
        let session =
            Handle::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, ptr::null(), ptr::null(), 0))?;
        check(WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS))?;
        let connection = Handle::new(WinHttpConnect(session.0, name.as_ptr(), server.port, 0))?;
        let flags = if server.https { WINHTTP_FLAG_SECURE } else { 0 };
        let (get, none) = (w!("GET"), ptr::null());
        let request =
            Handle::new(WinHttpOpenRequest(connection.0, get, path.as_ptr(), none, none, ptr::null(), flags))?;
        check(WinHttpSendRequest(request.0, none, 0, ptr::null(), 0, 0, 0))?;
        check(WinHttpReceiveResponse(request.0, ptr::null_mut()))?;

        let (mut status, mut length) = (0_u32, size_of::<u32>() as u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        let to = (&raw mut status).cast();
        check(WinHttpQueryHeaders(request.0, what, ptr::null(), to, &mut length, ptr::null_mut()))?;
        if status != 200 {
            return Err(Error::Status(status));
        }
        let mut piece = vec![0_u8; PIECE];
        loop {
            if !progress(file.len()) {
                return Err(Error::Cancelled);
            }
            let mut length = 0;
            check(WinHttpReadData(request.0, piece.as_mut_ptr().cast(), PIECE as u32, &mut length))?;
            if length == 0 {
                break;
            }
            file.extend_from_slice(&piece[..length as usize]);
            if file.len() > max {
                return Err(Error::Damaged);
            }
        }
    }
    Ok(file)
}

/// In hexadecimal.
pub fn sha256(data: &[u8]) -> String {
    let mut hash = [0_u8; 32];
    // SAFETY: both buffers come with their lengths.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            ptr::null(),
            0,
            data.as_ptr(),
            data.len() as u32,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    assert_eq!(status, 0, "SHA-256 is a part of Windows");
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    const HELLO: Expected<'static> =
        Expected { size: 5, hash: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824" };

    /// The answer to one request, and what was requested.
    fn ask(answer: &'static str, progress: impl FnMut(usize) -> bool) -> (Result<Vec<u8>, Error>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let length = stream.read(&mut request).unwrap();
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });
        let result = fetch(&Server { name: "127.0.0.1", port, https: false }, "/models/a.gz", &HELLO, progress);
        (result, server.join().unwrap())
    }

    #[test]
    fn gets_the_file() {
        let mut seen = Vec::new();
        let (file, request) = ask("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello", |bytes| {
            seen.push(bytes);
            true
        });
        assert_eq!(file.unwrap(), b"hello");
        assert_eq!((seen.first(), seen.last()), (Some(&0), Some(&5)));
        assert!(request.starts_with("GET /models/a.gz HTTP/1.1\r\n"), "{request}");
    }

    #[test]
    fn refuses_everything_else() {
        let go_on = |_: usize| true;
        let missing = ask("HTTP/1.1 404 Not Found\r\nContent-Length: 5\r\n\r\nhello", go_on).0;
        assert!(matches!(missing, Err(Error::Status(404))));
        for other in ["Hello", "hello!"] {
            let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{other}", other.len());
            assert!(matches!(ask(answer.leak(), go_on).0, Err(Error::Damaged)), "{other}");
        }
        // The connection was lost in the middle.
        assert!(matches!(ask("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel", go_on).0, Err(Error::Network(_))));
        let cancelled = ask("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello", |bytes| bytes < 5).0;
        assert!(matches!(cancelled, Err(Error::Cancelled)));
    }

    #[test]
    fn reports_a_missing_server() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let server = Server { name: "127.0.0.1", port, https: false };
        assert!(matches!(fetch(&server, "/", &HELLO, |_| true), Err(Error::Network(_))));
    }
}
