//! Records from the microphone. Nothing is written to disk.

use std::ptr;

use windows_sys::Win32::Media::Audio::{
    CALLBACK_NULL, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveInAddBuffer, waveInClose,
    waveInOpen, waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader,
};
use windows_sys::Win32::Media::{MMSYSERR_BADDEVICEID, MMSYSERR_NODRIVER};

use crate::asr::SAMPLE_RATE;
use crate::devices::{self, Device};

/// 40 ms: one bar of the overlay.
const BLOCK: usize = SAMPLE_RATE as usize / 25;
/// Over a second in reserve, in case the reading thread is late.
const BLOCKS: usize = 32;
const HEADER_SIZE: u32 = size_of::<WAVEHDR>() as u32;

/// The interface picks its own text for each variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicError {
    /// There is no microphone.
    Missing,
    /// Windows refused, with this WinMM code.
    Failed(u32),
}

fn check(code: u32) -> Result<(), MicError> {
    match code {
        0 => Ok(()),
        MMSYSERR_BADDEVICEID | MMSYSERR_NODRIVER => Err(MicError::Missing),
        code => Err(MicError::Failed(code)),
    }
}

struct Block {
    header: WAVEHDR,
    samples: [i16; BLOCK],
}

pub struct Microphone {
    device: HWAVEIN,
    /// Shared with the driver until the device is closed, so only reached through raw pointers.
    blocks: *mut [Block; BLOCKS],
    /// The block that will be filled next.
    current: usize,
    audio: Vec<f32>,
}

impl Microphone {
    /// From the default microphone if nothing is chosen or the chosen one is not connected.
    pub fn start(chosen: Option<&Device>) -> Result<Self, MicError> {
        let Some(number) = chosen.and_then(devices::number) else { return Self::open(WAVE_MAPPER) };
        match Self::open(number) {
            Err(MicError::Missing) => Self::open(WAVE_MAPPER), // it has just been unplugged
            result => result,
        }
    }

    fn open(number: u32) -> Result<Self, MicError> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let mut device = ptr::null_mut();
        // SAFETY: both pointers are valid for the call.
        check(unsafe { waveInOpen(&mut device, number, &format, 0, 0, CALLBACK_NULL) })?;
        let blocks = Box::new([const { Block { header: EMPTY_HEADER, samples: [0; BLOCK] } }; BLOCKS]);
        // From here on `drop` closes the device and frees the blocks.
        let mic = Self { device, blocks: Box::into_raw(blocks), current: 0, audio: Vec::new() };
        for i in 0..BLOCKS {
            let block = mic.block(i);
            // SAFETY: the block lives until the device is closed.
            unsafe {
                (*block).header.lpData = (&raw mut (*block).samples).cast();
                (*block).header.dwBufferLength = (BLOCK * 2) as u32;
                check(waveInPrepareHeader(device, &raw mut (*block).header, HEADER_SIZE))?;
                check(waveInAddBuffer(device, &raw mut (*block).header, HEADER_SIZE))?;
            }
        }
        // SAFETY: the device is open.
        check(unsafe { waveInStart(device) })?;
        Ok(mic)
    }

    /// Takes what has been recorded since the last call and reports every 40 ms of it.
    pub fn poll(&mut self, mut recorded: impl FnMut(&[f32])) -> Result<(), MicError> {
        for _ in 0..BLOCKS {
            let Some(samples) = self.take_block() else { break };
            recorded(samples);
            let block = self.block(self.current);
            // SAFETY: the driver has given this block back.
            check(unsafe {
                // If this fails, `finish` finds the block again, and nothing in it is new.
                (*block).header.dwBytesRecorded = 0;
                waveInAddBuffer(self.device, &raw mut (*block).header, HEADER_SIZE)
            })?;
            self.current = (self.current + 1) % BLOCKS;
        }
        Ok(())
    }

    /// Ends the recording and returns all of it.
    pub fn finish(mut self) -> Vec<f32> {
        // SAFETY: the device is open. This gives all blocks back, the last one partly filled.
        unsafe { waveInReset(self.device) };
        for _ in 0..BLOCKS {
            if self.take_block().is_none() {
                break;
            }
            self.current = (self.current + 1) % BLOCKS;
        }
        std::mem::take(&mut self.audio)
    }

    /// Copies the current block if the driver is done with it.
    fn take_block(&mut self) -> Option<&[f32]> {
        let block = self.block(self.current);
        // SAFETY: the driver changes the flags at any time, hence the volatile read. Once it has set WHDR_DONE,
        // it does not touch the block until it is added again.
        let samples = unsafe {
            if (&raw const (*block).header.dwFlags).read_volatile() & WHDR_DONE == 0 {
                return None;
            }
            let recorded = (&raw const (*block).header.dwBytesRecorded).read_volatile() as usize / 2;
            &(&(*block).samples)[..recorded.min(BLOCK)]
        };
        let before = self.audio.len();
        self.audio.extend(samples.iter().map(|&s| f32::from(s) / 32768.0));
        Some(&self.audio[before..])
    }

    fn block(&self, i: usize) -> *mut Block {
        // SAFETY: the array is allocated and `i` is in range.
        unsafe { (&raw mut (*self.blocks)[i]).cast() }
    }
}

const EMPTY_HEADER: WAVEHDR = WAVEHDR {
    lpData: ptr::null_mut(),
    dwBufferLength: 0,
    dwBytesRecorded: 0,
    dwUser: 0,
    dwFlags: 0,
    dwLoops: 0,
    lpNext: ptr::null_mut(),
    reserved: 0,
};

impl Drop for Microphone {
    fn drop(&mut self) {
        // SAFETY: after reset and close the driver no longer uses the blocks. Unprepared ones are ignored. If it does not
        // close, for example because the microphone is gone, it may still use them, so they are never freed.
        unsafe {
            waveInReset(self.device);
            for i in 0..BLOCKS {
                waveInUnprepareHeader(self.device, &raw mut (*self.block(i)).header, HEADER_SIZE);
            }
            if waveInClose(self.device) == 0 {
                drop(Box::from_raw(self.blocks));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::Devices;

    #[test]
    fn tells_a_missing_microphone_from_other_failures() {
        assert_eq!(check(0), Ok(()));
        assert_eq!(check(MMSYSERR_BADDEVICEID), Err(MicError::Missing));
        assert_eq!(check(4), Err(MicError::Failed(4)));
    }

    /// Opens every real microphone for half a second; the sound is dropped.
    #[test]
    #[ignore = "needs a microphone"]
    fn records_in_real_time() {
        let gone = Device { id: "gone".to_owned(), name: "gone".to_owned() };
        let chosen = [None, Some(gone)].into_iter().chain(Devices::now().unwrap().all.into_iter().map(Some));
        // At the same time, as the test would take long otherwise.
        let threads: Vec<_> = chosen.map(|device| std::thread::spawn(move || records(device.as_ref()))).collect();
        assert!(threads.into_iter().all(|thread| thread.join().is_ok()));
    }

    fn records(device: Option<&Device>) {
        let mut mic = Microphone::start(device).unwrap_or_else(|e| panic!("{device:?}: {e:?}"));
        let mut blocks = 0;
        for _ in 0..25 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            mic.poll(|_| blocks += 1).unwrap();
        }
        let seconds = mic.finish().len() as f32 / SAMPLE_RATE as f32;
        assert!(blocks >= 5, "{device:?}: only {blocks} blocks");
        assert!((0.2..0.8).contains(&seconds), "{device:?}: {seconds} s");
    }

    /// As if it had been unplugged.
    #[test]
    #[ignore = "needs a microphone"]
    fn keeps_the_sound_of_a_microphone_that_fails() {
        let mut mic = Microphone::start(None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        // SAFETY: the device is open. Later calls get the closed handle, which WinMM refuses.
        unsafe {
            waveInReset(mic.device);
            waveInClose(mic.device);
        }
        // SAFETY: the driver has given all blocks back.
        let recorded: u32 = (0..BLOCKS).map(|i| unsafe { (*mic.block(i)).header.dwBytesRecorded }).sum();
        assert!(recorded > 0);
        assert!(mic.poll(|_| {}).is_err());
        assert_eq!(mic.finish().len(), recorded as usize / 2);
    }
}
