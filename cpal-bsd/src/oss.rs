// From hushphone's cpal-bsd (https://github.com/katzenpost/hushphone), AGPL-3.0-only.
//! OSS, FreeBSD's sound system: `/dev/dsp`, which is the device `hw.snd.default_unit` names.

use std::ffi::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Mutex;

use upstream::{BackendSpecificError, StreamConfig};

pub const NAME: &str = "OSS /dev/dsp";

// sys/soundcard.h: _IOWR('P', n, int), but GETBLKSIZE is _IOR, and RESET and SYNC _IO.
const SNDCTL_DSP_RESET: c_ulong = 0x2000_5000;
const SNDCTL_DSP_SYNC: c_ulong = 0x2000_5001;
const SNDCTL_DSP_SPEED: c_ulong = 0xc004_5002;
const SNDCTL_DSP_GETBLKSIZE: c_ulong = 0x4004_5004;
const SNDCTL_DSP_SETFMT: c_ulong = 0xc004_5005;
const SNDCTL_DSP_CHANNELS: c_ulong = 0xc004_5006;
const AFMT_S16_NE: c_int = if cfg!(target_endian = "little") { 0x10 } else { 0x20 };

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
}

/// `/dev/dsp` held open to record (0) and to play (1), by [`hold`].
static HELD: Mutex<[Option<File>; 2]> = Mutex::new([None, None]);

/// Open `/dev/dsp` now, to record and to play, and keep it for the rest of the run. Each stream
/// then plays or records on a duplicate of it rather than opening the device, which a process in
/// a sandbox that refuses paths (sloth, in Capsicum's capability mode) cannot do. Returns the
/// descriptors held, recording first; a device that does not open is not held, and its streams
/// fail as they would have.
pub fn hold() -> [Option<c_int>; 2] {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let mut fds = [None, None];
    for (i, play) in [false, true].into_iter().enumerate() {
        if held[i].is_none() {
            held[i] = OpenOptions::new().read(!play).write(play).open("/dev/dsp").ok();
        }
        fds[i] = held[i].as_ref().map(|f| f.as_raw_fd());
    }
    fds
}

/// The device to play or record on: a duplicate of the held one, whatever it did last stopped,
/// or else `/dev/dsp` opened now. And whether it is the held one.
fn device(play: bool) -> std::io::Result<(File, bool)> {
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = &held[usize::from(play)] {
        let d = f.try_clone()?;
        // SAFETY: an ioctl without an argument, on a descriptor of ours.
        unsafe { ioctl(d.as_raw_fd(), SNDCTL_DSP_RESET) };
        return Ok((d, true));
    }
    Ok((OpenOptions::new().read(!play).write(play).open("/dev/dsp")?, false))
}

/// `/dev/dsp`, open to play or record; closed, after playing what it holds, when dropped.
pub struct Hdl {
    f: File,
    /// A duplicate of the held device, which stays open when this closes.
    held: bool,
    play: bool,
}

impl Drop for Hdl {
    /// Closing a duplicate leaves the device open, so it is drained, or stopped, here first.
    fn drop(&mut self) {
        if self.held {
            let request = if self.play { SNDCTL_DSP_SYNC } else { SNDCTL_DSP_RESET };
            // SAFETY: an ioctl without an argument, on a descriptor of ours.
            unsafe { ioctl(self.f.as_raw_fd(), request) };
        }
    }
}

impl Hdl {
    /// OSS starts on the first read or write.
    pub fn start(&self) -> bool {
        true
    }

    /// Blocks until `b` is full.
    pub fn read(&self, b: &mut [u8]) -> bool {
        (&self.f).read_exact(b).is_ok()
    }

    /// Blocks until all of `b` is taken.
    pub fn write(&self, b: &[u8]) -> bool {
        (&self.f).write_all(b).is_ok()
    }
}

/// `/dev/dsp` opened to play or record native-endian 16-bit samples, at `want`'s rate and
/// channels, or else at 48 kHz in stereo, which the kernel converts to and from the card's; with
/// the rate, channels and frames per block it agreed to.
pub fn open(play: bool, want: Option<&StreamConfig>) -> Result<(Hdl, u32, u16, usize), BackendSpecificError> {
    let err = |what: String| BackendSpecificError { description: format!("OSS: {what}") };
    let (f, held) = device(play).map_err(|e| err(format!("/dev/dsp: {e}")))?;
    let set = |request, mut v: c_int| match unsafe { ioctl(f.as_raw_fd(), request, &mut v) } {
        0 => Ok(v),
        _ => Err(err(format!("ioctl {request:#x}: {}", std::io::Error::last_os_error()))),
    };
    if set(SNDCTL_DSP_SETFMT, AFMT_S16_NE)? != AFMT_S16_NE {
        return Err(err("the device takes no 16-bit samples".into()));
    }
    let chans = set(SNDCTL_DSP_CHANNELS, want.map_or(2, |c| c.channels.into()))?;
    let rate = set(SNDCTL_DSP_SPEED, want.map_or(48000, |c| c.sample_rate as c_int))?;
    if want.is_some_and(|c| (c.sample_rate as c_int, c_int::from(c.channels)) != (rate, chans)) {
        return Err(err(format!("the device runs at {rate} Hz with {chans} channels")));
    }
    let block = set(SNDCTL_DSP_GETBLKSIZE, 0)? as usize / (2 * chans as usize);
    Ok((Hdl { f, held, play }, rate as u32, chans as u16, block.max(1)))
}
