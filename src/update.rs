//! A newer version of the program on GitHub, and how it takes the place of this one.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, ptr, thread};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetSystemMetrics, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    SM_SHUTTINGDOWN,
};

use crate::download::{self, Error, Expected, Server};
use crate::settings;

/// Not api.github.com: it allows 60 requests an hour from one address, which many people may share.
const SERVER: Server = Server { name: "github.com", port: 443, https: true };
/// The files of a release: the program, and what `examples/release.rs` says about it.
const PROGRAM: &str = "capscribe.exe";
const DESCRIPTION: &str = "update.json";
const MAX_DESCRIPTION: usize = 64 * 1024;

/// Between two tries to change a file that is in use.
const PAUSE: Duration = Duration::from_millis(200);
/// A new program that has run for so long is a good one.
const WATCH: Duration = Duration::from_secs(30);

/// Tells the new program that the old one is about to quit. Every later version has to understand it.
pub const UPDATED: &str = "--updated";

/// The content of `update.json`. Every later version has to keep these fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Its tag has a "v" before it.
    pub version: String,
    size: usize,
    /// In hexadecimal.
    sha256: String,
}

/// The program that [`store`] has written, kept in a file until the next start.
#[derive(Serialize, Deserialize)]
struct Stored {
    release: Release,
    /// It has been put in the place of an older program once. If that one is back, it could not run.
    tried: bool,
}

impl Stored {
    fn path() -> PathBuf {
        settings::directory().join("update.json")
    }

    fn read() -> Option<Self> {
        serde_json::from_slice(&fs::read(Self::path()).ok()?).ok()
    }

    /// Whether to start it in the place of the program of the version `current` without asking the user.
    fn is_wanted(&self, current: &str) -> bool {
        !self.tried && numbers(&self.release.version) > numbers(current)
    }

    fn save(&self) -> io::Result<()> {
        settings::replace(&Self::path(), &serde_json::to_vec_pretty(self)?)
    }
}

/// Where the releases are.
fn releases() -> String {
    env!("CARGO_PKG_REPOSITORY").trim_start_matches("https://github.com").to_owned() + "/releases"
}

/// Blocks until the server answers. `None` if there is nothing newer than this program.
pub fn find() -> Result<Option<Release>, Error> {
    let path = format!("{}/latest/download/{DESCRIPTION}", releases());
    let description = download::get(&SERVER, &path, MAX_DESCRIPTION, |_| true)?;
    newer(&description, env!("CARGO_PKG_VERSION")).ok_or(Error::Damaged)
}

/// `None` if this is not a description.
fn newer(description: &[u8], current: &str) -> Option<Option<Release>> {
    let release: Release = serde_json::from_slice(description).ok()?;
    let is_newer = numbers(&release.version)? > numbers(current)?;
    Some(is_newer.then_some(release))
}

/// Like 1.2.3.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let numbers: Result<Vec<_>, _> = version.split('.').map(str::parse).collect();
    numbers.ok()?.try_into().ok()
}

impl Release {
    /// Of this version of the program.
    pub fn of(program: &[u8]) -> Self {
        let version = env!("CARGO_PKG_VERSION").to_owned();
        Self { version, size: program.len(), sha256: download::sha256(program) }
    }

    /// Blocks until the program is here. `progress` gets the percentage and returns whether to go on.
    pub fn download(&self, mut progress: impl FnMut(usize) -> bool) -> Result<Vec<u8>, Error> {
        let path = format!("{}/download/v{}/{PROGRAM}", releases(), self.version);
        let expected = Expected { size: self.size, hash: &self.sha256 };
        download::fetch(&SERVER, &path, &expected, |bytes| progress(bytes * 100 / self.size.max(1)))
    }

    /// Whether this version has already been put in the place of this program and could not run.
    pub fn has_failed(&self) -> bool {
        Stored::read().is_some_and(|stored| stored.tried && stored.release == *self)
    }

    /// Whether it is downloaded and can be installed.
    pub fn is_stored(&self) -> bool {
        let program = || fs::read(beside(&env::current_exe().ok()?, "new")).ok();
        Stored::read().is_some_and(|stored| stored.release == *self) && program().is_some_and(|program| self.is(&program))
    }

    fn is(&self, program: &[u8]) -> bool {
        program.len() == self.size && download::sha256(program) == self.sha256
    }
}

/// Whether the program may change its folder. Better to know it before the download.
pub fn check_folder() -> io::Result<()> {
    let test = beside(&env::current_exe()?, "test");
    File::create(&test)?;
    fs::remove_file(test)
}

/// Writes the new program next to this one.
pub fn store(release: &Release, program: &[u8]) -> io::Result<()> {
    let new = beside(&env::current_exe()?, "new");
    let written = File::create(&new).and_then(|mut file| {
        file.write_all(program)?;
        file.sync_all()?;
        Stored { release: release.clone(), tried: release.has_failed() }.save()
    });
    if written.is_err() {
        discard(); // the disk may be full
    }
    written
}

/// The opposite of `store`.
pub fn discard() {
    if let Ok(exe) = env::current_exe() {
        let _ = fs::remove_file(beside(&exe, "new"));
    }
}

/// The new program, which this one has started in its place.
pub struct Started {
    exe: PathBuf,
    program: Child,
    arguments: Vec<&'static str>,
    last: String,
}

/// The new program runs well, so an older copy of it may install the same version too.
pub fn succeeded() {
    if Stored::read().is_some_and(|stored| stored.tried) {
        let _ = fs::remove_file(Stored::path());
    }
}

/// Like [`replace`], if there is a stored program that is newer than this one and was not tried yet.
pub fn replace_at_start(arguments: Vec<&'static str>, last: &str) -> Option<Result<Started, Failure>> {
    let stored = Stored::read()?;
    if !stored.is_wanted(env!("CARGO_PKG_VERSION")) || !stored.release.is_stored() {
        return None;
    }
    Some(replace(arguments, last.to_owned()))
}

/// Puts the stored program in the place of this one and starts it. It waits until this one lets go of the keyboard.
/// `last` is for [`last_phrase`].
pub fn replace(arguments: Vec<&'static str>, last: String) -> Result<Started, Failure> {
    let exe = env::current_exe().map_err(Failure::NotReplaced)?;
    patiently(|| swap(&exe)).map_err(Failure::NotReplaced)?;
    // Before it runs: if it crashes, the next start must not try it again.
    let tried = || Stored { tried: true, ..Stored::read().ok_or(ErrorKind::NotFound)? }.save();
    let started = match patiently(tried) {
        Ok(()) => patiently(|| start(&exe, &arguments, &last)).map_err(Failure::TakenBack),
        Err(e) => Err(Failure::NotReplaced(e)),
    };
    match started {
        Ok(program) => Ok(Started { exe, program, arguments, last }),
        Err(failure) => {
            patiently(|| fs::rename(beside(&exe, "old"), &exe)).map_err(Failure::Lost)?;
            Err(failure)
        }
    }
}

/// Tries it for some seconds: Windows or an antivirus may still be busy with the file.
fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..25 {
        if let Ok(done) = action() {
            return Ok(done);
        }
        thread::sleep(PAUSE);
    }
    action()
}

fn start(exe: &Path, arguments: &[&str], last: &str) -> io::Result<Child> {
    // Without this Windows would show a message about a missing DLL, and the program would only end once it is closed.
    // SAFETY: plain calls.
    let mode = unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let program = Command::new(exe).args(arguments).stdin(Stdio::piped()).spawn();
    // SAFETY: a plain call.
    unsafe { SetErrorMode(mode) };
    let mut program = program?;
    // Without it the user can only not copy the phrase any more.
    let _ = program.stdin.take().map(|mut input| input.write_all(last.as_bytes()));
    Ok(program)
}

/// The new program is not in the place of the old one.
#[derive(Debug)]
pub enum Failure {
    /// It was not even started. The old one is in its place.
    NotReplaced(io::Error),
    /// It could not run. The old one is in its place again and runs.
    TakenBack(io::Error),
    /// It could not run, and the old one could not get its place back.
    Lost(io::Error),
}

impl Started {
    /// Blocks until the new program has run for a while. If it crashes, the old one takes its place again and starts:
    /// a program that does not run could not update itself any more.
    pub fn watch(mut self) -> Result<(), Failure> {
        let until = Instant::now() + WATCH;
        while Instant::now() < until {
            match self.program.try_wait() {
                Ok(None) => self.wait(until),
                // Windows ends the programs in the same way before it shuts down.
                // SAFETY: a plain call.
                Ok(Some(code)) if !code.success() && unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } == 0 => {
                    self.take_back().map_err(Failure::Lost)?;
                    return Err(Failure::TakenBack(io::Error::other(code.to_string())));
                }
                _ => break, // the user has quit it
            }
        }
        Ok(())
    }

    /// Until the program ends. This thread still has hidden windows: Windows and other programs wait for their answers.
    fn wait(&self, until: Instant) {
        let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
        let program = self.program.as_raw_handle();
        // SAFETY: the handle is open as long as `self`, and the message is only read after it was filled.
        unsafe {
            MsgWaitForMultipleObjects(1, &program, 0, left, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
    }

    fn take_back(&self) -> io::Result<()> {
        patiently(|| fs::rename(beside(&self.exe, "old"), &self.exe))?;
        start(&self.exe, &self.arguments, &self.last).map(drop)
    }
}

/// What the old program has left for the user to copy. It is not in a file, because phrases are never stored.
pub fn last_phrase() -> String {
    let mut last = String::new();
    let _ = io::stdin().read_to_string(&mut last);
    last
}

/// Windows does not let anyone change a program that is running, but it can have another name.
fn swap(exe: &Path) -> io::Result<()> {
    let (new, old) = (beside(exe, "new"), beside(exe, "old"));
    let _ = fs::remove_file(&old);
    // This way there is a program at every moment, even if the power fails.
    if fs::hard_link(exe, &old).and_then(|()| fs::rename(&new, exe)).is_ok() {
        return Ok(());
    }
    // Not every disk can do that.
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old)?;
    fs::rename(&new, exe).inspect_err(|_| drop(fs::rename(&old, exe)))
}

/// Deletes what is left of an update. `keeps_new` leaves the stored program for the next start.
pub fn clean_up(keeps_new: bool) {
    let Ok(exe) = env::current_exe() else { return };
    let names = if keeps_new { &["old"][..] } else { &["old", "new"] };
    let mut left: Vec<_> = names.iter().map(|name| beside(&exe, name)).filter(|file| file.exists()).collect();
    if left.is_empty() {
        return;
    }
    thread::spawn(move || {
        // The old program is still running while it watches this one.
        let until = Instant::now() + WATCH + Duration::from_secs(10);
        while Instant::now() < until {
            left.retain(|file| fs::remove_file(file).is_err_and(|e| e.kind() != ErrorKind::NotFound));
            if left.is_empty() {
                break;
            }
            thread::sleep(PAUSE);
        }
    });
}

/// `capscribe.exe.old` for `capscribe.exe`.
fn beside(exe: &Path, extension: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_newer_version() {
        let find = |version: &str| {
            newer(format!(r#"{{"version": "{version}", "size": 5, "sha256": "2cf2", "new": 1}}"#).as_bytes(), "0.9.1")
        };
        for new in ["0.9.2", "0.10.0", "1.0.0"] {
            let release = Release { version: new.to_owned(), size: 5, sha256: "2cf2".to_owned() };
            assert_eq!(find(new), Some(Some(release)));
        }
        for old in ["0.9.1", "0.9.0", "0.1.12"] {
            assert_eq!(find(old), Some(None), "{old}");
        }
        for wrong in ["", "1.0", "1.0.0-beta", "v1.0.0", "1.0.0/.."] {
            assert_eq!(find(wrong), None, "{wrong}");
        }
        assert_eq!(newer(b"<html>", "0.9.1"), None);
        assert_eq!(releases(), "/kxs1024/capscribe/releases");
    }

    /// Otherwise the program never finds an update.
    #[test]
    fn understands_its_own_description() {
        let release = Release::of(b"hello");
        let description = serde_json::to_vec(&release).unwrap();
        assert_eq!(newer(&description, "0.0.0"), Some(Some(release)));
        assert_eq!(newer(&description, env!("CARGO_PKG_VERSION")), Some(None));
    }

    #[test]
    fn installs_a_newer_version_only_once() {
        let stored = |version: &str, tried| {
            let release = Release { version: version.to_owned(), size: 5, sha256: "2cf2".to_owned() };
            Stored { release, tried }
        };
        assert!(stored("1.0.1", false).is_wanted("1.0.0"));
        assert!(!stored("1.0.1", true).is_wanted("1.0.0"));
        for old in ["1.0.0", "0.9.9", "", "1.0"] {
            assert!(!stored(old, false).is_wanted("1.0.0"), "{old}");
        }
    }

    #[test]
    fn waits_for_a_busy_file() {
        let mut tries = 0;
        let result = patiently(|| {
            tries += 1;
            if tries < 3 { Err(ErrorKind::PermissionDenied.into()) } else { Ok(tries) }
        });
        assert_eq!(result.unwrap(), 3);
    }

    #[test]
    fn recognizes_the_program_that_was_downloaded() {
        let release = Release::of(b"hello");
        assert!(release.is(b"hello") && !release.is(b"hellO") && !release.is(b"hell"));
    }

    #[test]
    fn takes_the_place_of_the_old_program() {
        let folder = env::temp_dir().join(format!("capscribe-test-{}-update", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let exe = folder.join(PROGRAM);
        let read = |name: &str| fs::read_to_string(folder.join(name)).ok();
        fs::write(&exe, "1").unwrap();
        // The second time the file of the first time is still there.
        for (new, old) in [("2", "1"), ("3", "2")] {
            fs::write(beside(&exe, "new"), new).unwrap();
            swap(&exe).unwrap();
            assert_eq!([read(PROGRAM), read("capscribe.exe.old")], [Some(new.to_owned()), Some(old.to_owned())]);
            assert_eq!(read("capscribe.exe.new"), None);
        }
        // Nothing is lost if it fails.
        fs::remove_file(beside(&exe, "old")).unwrap();
        fs::create_dir(beside(&exe, "old")).unwrap();
        fs::write(folder.join("capscribe.exe.old/file"), "").unwrap();
        fs::write(beside(&exe, "new"), "4").unwrap();
        assert!(swap(&exe).is_err());
        assert_eq!(read(PROGRAM).as_deref(), Some("3"));
        fs::remove_dir_all(folder).unwrap();
    }

    /// The programs are copies of this one. The new one has some bytes at its end, which Windows ignores.
    #[test]
    fn takes_back_a_program_that_crashes() {
        let folder = env::temp_dir().join(format!("capscribe-test-{}-crash", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (exe, old) = (folder.join(PROGRAM), fs::read(env::current_exe().unwrap()).unwrap());
        let new = [old.as_slice(), b"new"].concat();
        // The first one prints its help and quits, the second one fails.
        for (argument, crashes) in [("--help", false), ("--wrong", true)] {
            fs::write(&exe, &new).unwrap();
            fs::write(beside(&exe, "old"), &old).unwrap();
            let program = start(&exe, &[argument], "phrase").unwrap();
            let started = Started { exe: exe.clone(), program, arguments: vec!["--help"], last: String::new() };
            assert_eq!(matches!(started.watch(), Err(Failure::TakenBack(_))), crashes, "{argument}");
            assert!(fs::read(&exe).unwrap() == if crashes { &old } else { &new }[..], "{argument}");
        }
        // The one that was started again may still be running.
        while fs::remove_dir_all(&folder).is_err_and(|e| e.kind() != ErrorKind::NotFound) {
            thread::sleep(PAUSE);
        }
    }

    /// The address of the last release leads to another server.
    #[test]
    #[ignore = "needs the internet"]
    fn github_gives_a_file_of_the_last_release() {
        let path = "/yt-dlp/yt-dlp/releases/latest/download/SHA2-256SUMS";
        let file = download::get(&SERVER, path, MAX_DESCRIPTION, |_| true).unwrap();
        assert!(String::from_utf8(file).unwrap().contains("yt-dlp.exe"));
    }
}
