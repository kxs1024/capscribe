//! The web page and its field that have the focus in a browser, found through UI Automation.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use std::{io, ptr, thread};

use windows::Win32::Globalization::IdnToUnicode;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY,
};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetUBound};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTreeWalker, IUIAutomationValuePattern,
    UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_ValuePatternId,
};
use windows::core::Result;

/// A browser starts to describe its pages to other programs only when it is first asked. That takes up to two seconds on
/// a huge page, and mostly passes while the user is speaking. Later answers come in a few milliseconds.
pub const TIME_LIMIT: Duration = Duration::from_secs(3);
/// For one call, so that a browser that hangs does not hold the thread.
const CALL_LIMIT_MS: u32 = 900;
const RETRY_AFTER: Duration = Duration::from_millis(30);

const BROWSERS: [&str; 7] = ["chrome", "msedge", "firefox", "brave", "vivaldi", "opera", "browser"];

/// `app` is the name of the program file without the extension. `browser` is Yandex Browser.
pub fn is_browser(app: &str) -> bool {
    BROWSERS.iter().any(|browser| browser.eq_ignore_ascii_case(app))
}

/// Where the cursor is in a browser. Everything but the site is only for comparing and is never stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Domain of the page. `None` in the address bar and on pages that are not from the web.
    pub site: Option<String>,
    /// Of the whole page, even if the cursor is in a frame from another site.
    address: String,
    /// The number of the field, given by the browser.
    field: Vec<i32>,
}

impl Place {
    /// Whether text meant for `self` may be typed here. Pages change their fields and address by themselves, so that
    /// only counts as another place if the user has `acted` in the meantime: pressed a key or a mouse button.
    pub fn is_left_for(&self, now: &Self, acted: bool) -> bool {
        self.site != now.site || acted && self != now
    }
}

struct Request {
    id: u32,
    process: u32,
}

/// Looks for places on a thread of its own, because a browser may be slow to answer.
pub struct Finder(Sender<Request>);

impl Finder {
    /// `on_found` gets the number of the request, and `None` if the place is unknown. It is called on another thread,
    /// which ends when the finder is dropped.
    pub fn new(on_found: impl Fn(u32, Option<Place>) + Send + 'static) -> io::Result<Self> {
        let (sender, requests) = channel();
        thread::Builder::new().name("site".to_owned()).spawn(move || run(&requests, on_found))?;
        Ok(Self(sender))
    }

    /// `process` owns the active window.
    pub fn find(&self, id: u32, process: u32) {
        // The thread only ends when this sender is dropped.
        let _ = self.0.send(Request { id, process });
    }
}

fn run(requests: &Receiver<Request>, on_found: impl Fn(u32, Option<Place>)) {
    let mut automation = None;
    while let Ok(mut request) = requests.recv() {
        let mut start = Instant::now();
        let place = loop {
            if automation.is_none() {
                automation = Automation::new().ok();
            }
            if let Some(Ok(Some(place))) = automation.as_ref().map(|automation| automation.look(request.process)) {
                break Some(place);
            }
            if start.elapsed() >= TIME_LIMIT {
                break None;
            }
            match requests.recv_timeout(RETRY_AFTER) {
                // Nobody waits for the older one any more.
                Ok(newer) => (request, start) = (newer, Instant::now()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        on_found(request.id, place);
    }
}

struct Automation {
    client: IUIAutomation2,
    walker: IUIAutomationTreeWalker,
}

impl Automation {
    fn new() -> Result<Self> {
        // SAFETY: plain calls. The thread uses COM until it ends.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let client: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            client.SetConnectionTimeout(CALL_LIMIT_MS)?;
            client.SetTransactionTimeout(CALL_LIMIT_MS)?;
            let walker = client.RawViewWalker()?;
            Ok(Self { client, walker })
        }
    }

    /// `None` if the browser does not tell where the cursor is, at least not yet.
    fn look(&self, process: u32) -> Result<Option<Place>> {
        // SAFETY: plain calls on objects that are alive.
        unsafe {
            let focus = self.client.GetFocusedElement()?;
            if focus.CurrentProcessId()? as u32 != process {
                return Ok(None);
            }
            let mut documents = Vec::new();
            let mut element = focus.clone();
            loop {
                if element.CurrentControlType()? == UIA_DocumentControlTypeId {
                    documents.push(element.clone());
                }
                match self.walker.GetParentElement(&element) {
                    Ok(parent) => element = parent,
                    // The desktop has no parent. After a real failure the documents found so far may be only frames.
                    Err(e) if e.code().is_ok() => break,
                    Err(e) => return Err(e),
                }
            }
            let field = runtime_id(&focus)?;
            let Some(outermost) = documents.last() else {
                // The address bar; in Firefox it is a list. Anything else means that the browser does not show its pages
                // yet.
                let address_bar = [UIA_EditControlTypeId, UIA_ComboBoxControlTypeId].contains(&focus.CurrentControlType()?);
                return Ok(address_bar.then(|| Place { site: None, address: String::new(), field }));
            };
            let outermost = address(outermost)?;
            if outermost.is_empty() {
                return Ok(None);
            }
            // The page is the outermost document from the web; those inside are frames. The interface of some browsers,
            // like Vivaldi, is a document too, and the pages are inside it.
            let web = documents.iter().rev().filter_map(|document| address(document).ok()).find_map(|address| {
                let site = domain(&address)?;
                Some((Some(site), address))
            });
            let (site, address) = web.unwrap_or((None, outermost));
            Ok(Some(Place { site, address, field }))
        }
    }
}

fn address(document: &IUIAutomationElement) -> Result<String> {
    // SAFETY: plain calls on objects that are alive.
    unsafe {
        let value: IUIAutomationValuePattern = document.GetCurrentPatternAs(UIA_ValuePatternId)?;
        Ok(value.CurrentValue()?.to_string())
    }
}

fn runtime_id(element: &IUIAutomationElement) -> Result<Vec<i32>> {
    /// Frees the array also after an error.
    struct Array(*mut SAFEARRAY);

    impl Drop for Array {
        fn drop(&mut self) {
            // SAFETY: the array belongs to us.
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }

    // SAFETY: the array has one dimension of 32-bit numbers, as documented.
    unsafe {
        let array = Array(element.GetRuntimeId()?);
        (0..=SafeArrayGetUBound(array.0, 1)?)
            .map(|index| {
                let mut number = 0;
                SafeArrayGetElement(array.0, &index, ptr::from_mut(&mut number).cast())?;
                Ok(number)
            })
            .collect()
    }
}

/// `None` if the page is not from the web, like a file or the settings of the browser.
fn domain(address: &str) -> Option<String> {
    let (scheme, rest) = address.split_once("://")?;
    if !["http", "https"].iter().any(|web| web.eq_ignore_ascii_case(scheme)) {
        return None;
    }
    let server = rest.split(['/', '\\', '?', '#']).next()?;
    let server = server.rsplit('@').next()?; // a user name and a password may be before it
    let host = match server.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => host, // not a part of an IPv6 address
        _ => server,
    };
    (!host.is_empty()).then(|| readable(&host.to_lowercase()))
}

/// Browsers give domains like «пример.рф» in the form `xn--e1afmkfd.xn--p1ai`. It stays so if the last part is Latin:
/// Cyrillic letters could pass for Latin ones there and imitate a well-known site.
fn readable(host: &str) -> String {
    if !host.rsplit('.').next().is_some_and(|last| last.starts_with("xn--")) {
        return host.to_owned();
    }
    let encoded: Vec<u16> = host.encode_utf16().collect();
    let mut decoded = [0; 256]; // a domain has up to 255 characters
    // SAFETY: both buffers come with their sizes.
    let len = unsafe { IdnToUnicode(0, &encoded, Some(&mut decoded)) };
    if len > 0 { String::from_utf16_lossy(&decoded[..len as usize]) } else { host.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_the_domain_from_the_address() {
        for (address, expected) in [
            ("https://Docs.Example.org/path?q=a@b.c", "docs.example.org"),
            ("http://localhost:8080", "localhost"),
            ("https://user:secret@example.org:443/", "example.org"),
            ("https://example.org?next=http://other.org", "example.org"),
            ("https://example.org#@other.org", "example.org"),
            ("http://[2001:db8::1]:80/", "[2001:db8::1]"),
            ("http://[2001:db8::1]/", "[2001:db8::1]"),
            ("https://xn--e1afmkfd.xn--p1ai/", "пример.рф"),
            ("HTTPS://Пример.рф/", "пример.рф"),
            ("https://xn--80ak6aa92e.com/", "xn--80ak6aa92e.com"), // looks like apple.com
        ] {
            assert_eq!(domain(address).as_deref(), Some(expected), "{address}");
        }
        for address in ["", "about:blank", "file:///C:/test.html", "chrome://settings", "https:///", "blob:https://a.b/c"]
        {
            assert_eq!(domain(address), None, "{address}");
        }
    }

    #[test]
    fn knows_browsers() {
        assert!(is_browser("Chrome") && is_browser("browser"));
        assert!(!is_browser("Notepad") && !is_browser(""));
    }

    #[test]
    fn notices_another_place() {
        let place = |site: Option<&str>, address: &str, field| Place {
            site: site.map(str::to_owned),
            address: address.to_owned(),
            field: vec![field],
        };
        let start = place(Some("chat.org"), "https://chat.org/1", 1);
        assert!(!start.is_left_for(&start, true));
        for other in [place(Some("chat.org"), "https://chat.org/2", 1), place(Some("chat.org"), "https://chat.org/1", 2)]
        {
            assert!(start.is_left_for(&other, true));
            assert!(!start.is_left_for(&other, false));
        }
        for other in [place(Some("other.org"), "https://other.org", 1), place(None, "", 1)] {
            assert!(start.is_left_for(&other, false));
        }
    }
}
