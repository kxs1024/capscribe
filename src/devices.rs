//! The microphones that Windows knows. They are recorded with WinMM, which only has short names for them and numbers that
//! change, so the list for the user comes from the newer Core Audio.

use std::sync::mpsc::channel;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};
use windows::core::Result;
use windows_sys::Win32::Media::Audio::{waveInGetNumDevs, waveInMessage};
use windows_sys::Win32::Media::Multimedia::{DRV_QUERYFUNCTIONINSTANCEID, DRV_QUERYFUNCTIONINSTANCEIDSIZE};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    /// Windows keeps it as long as the device is in the same socket.
    pub id: String,
    /// As in the sound settings of Windows.
    pub name: String,
}

#[derive(Debug)]
pub struct Devices {
    /// The ones that are connected.
    pub all: Vec<Device>,
    /// The one that Windows gives to programs that do not ask for another.
    pub default: Option<Device>,
}

impl Devices {
    /// `None` if Windows does not answer.
    pub fn now() -> Option<Self> {
        let (sender, receiver) = channel();
        // On its own thread: COM may already be set up in another way on this one.
        std::thread::spawn(move || {
            // SAFETY: the thread uses COM only between these two calls.
            unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                    let _ = sender.send(list().ok());
                    CoUninitialize();
                }
            }
        });
        // The sound service may hang, and the settings window or a dictation is waiting. Usually it takes a few milliseconds.
        receiver.recv_timeout(Duration::from_millis(500)).ok().flatten()
    }

    pub fn find(&self, device: &Device) -> Option<usize> {
        let same_id = self.all.iter().position(|other| other.id == device.id);
        same_id.or_else(|| self.all.iter().position(|other| other.name == device.name)) // in another socket
    }
}

/// COM must be ready on this thread.
fn list() -> Result<Devices> {
    // SAFETY: plain calls on objects that are alive.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)?;
        let found = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let all = (0..found.GetCount()?).filter_map(|i| describe(&found.Item(i).ok()?).ok()).collect();
        // Fails if there is no microphone.
        let default = enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).and_then(|device| describe(&device)).ok();
        Ok(Devices { all, default })
    }
}

fn describe(device: &IMMDevice) -> Result<Device> {
    // SAFETY: the text is copied before it is freed.
    unsafe {
        let text = device.GetId()?;
        let id = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
        Ok(Device { id: id?, name })
    }
}

/// The number of a device for WinMM. `None` if it is not connected.
pub fn number(device: &Device) -> Option<u32> {
    with_id(&device.id).or_else(|| {
        let devices = Devices::now()?;
        with_id(&devices.all[devices.find(device)?].id)
    })
}

fn with_id(wanted: &str) -> Option<u32> {
    // SAFETY: a plain call.
    let numbers = 0..unsafe { waveInGetNumDevs() };
    numbers.into_iter().find(|&number| id(number).is_some_and(|id| id == wanted))
}

/// See [`Device::id`].
fn id(number: u32) -> Option<String> {
    let mut bytes = 0u32;
    // SAFETY: the pointers are valid for the calls, and the last one comes with its size. The number takes the place of a
    // handle, as WinMM wants it.
    unsafe {
        let device = number as usize as _;
        if waveInMessage(device, DRV_QUERYFUNCTIONINSTANCEIDSIZE, (&raw mut bytes) as usize, 0) != 0 {
            return None;
        }
        let mut text = vec![0u16; bytes as usize / 2];
        if waveInMessage(device, DRV_QUERYFUNCTIONINSTANCEID, text.as_mut_ptr() as usize, text.len() * 2) != 0 {
            return None;
        }
        Some(until_null(&text))
    }
}

fn until_null(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|&c| c == 0).next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str) -> Device {
        Device { id: id.to_owned(), name: name.to_owned() }
    }

    #[test]
    fn finds_a_device_that_was_connected_again() {
        let devices = Devices { all: vec![device("1", "Headset"), device("2", "Webcam")], default: None };
        assert_eq!(devices.find(&device("2", "Headset")), Some(1));
        assert_eq!(devices.find(&device("3", "Webcam")), Some(1));
        assert_eq!(devices.find(&device("3", "Desk")), None);
        assert_eq!(number(&device("no such id", "no such name")), None);
        assert_eq!(number(&device("", "")), None);
    }

    /// Both interfaces of Windows must mean the same microphones.
    #[test]
    #[ignore = "needs a microphone"]
    fn every_device_can_be_recorded() {
        let devices = Devices::now().unwrap();
        assert!(devices.default.as_ref().is_some_and(|default| devices.all.contains(default)), "{devices:?}");
        for device in &devices.all {
            let number = number(device).unwrap_or_else(|| panic!("{device:?}"));
            assert_eq!(id(number).as_ref(), Some(&device.id));
            // In another socket.
            let moved = Device { id: "moved".to_owned(), name: device.name.clone() };
            assert_eq!(super::number(&moved), Some(number));
        }
    }
}
