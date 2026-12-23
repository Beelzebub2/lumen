//! Where this PC's sound is captured, always as 7.1 at 48 kHz: an output with fewer channels leaves the others
//! silent, and Windows hands over every channel of a 5.1 or 7.1 output as it is.
//!
//! Lumen listens to every program except itself ("process loopback"). That has one gap: some stereo outputs, such as
//! gaming headsets, take 5.1 from a program and mix it down in their own driver, and process loopback then has the
//! two front channels only, without the voices in the centre. [`Watch`] notices such a program on the default output,
//! and Lumen listens to that output itself until the program is done. What plays on other outputs is not heard then.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

use lumen_kit::sound::{Frame, RATE, SILENCE};
use windows::core::{implement, IUnknown, Interface, Ref, GUID, HRESULT, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, AudioSessionStateActive, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, BLOB, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

use super::sound::heard_within;

const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT.
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
/// KSAUDIO_SPEAKER_7POINT1_SURROUND: the channels of a [`Frame`], in its order.
const SEVEN_ONE: u32 = 0x63F;
/// The capture buffer, in 100 ns units: 100 ms, so a busy PC does not lose sound.
const BUFFER: i64 = 1_000_000;
/// How often [`Watch`] looks at what the programs play.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Listening to the output goes on this long after a program last used more than the front channels: films have
/// quiet moments.
const KEEP: Duration = Duration::from_secs(10);
/// A phone's sound in a Lumen window counts as playing for this long after it was last heard.
const OWN_SOUND: Duration = Duration::from_secs(2);
/// ENDPOINT_HARDWARE_SUPPORT_VOLUME and _MUTE: the device does it after the point where Lumen listens.
const HARDWARE_VOLUME: u32 = 1;
const HARDWARE_MUTE: u32 = 2;

/// What a capture thread needs before it starts, for as long as it runs: COM.
pub struct Ready;

impl Ready {
    pub fn new() -> Ready {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Ready
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Every program but Lumen.
    Programs,
    /// The output with this ID, as it plays.
    Output(HSTRING),
}

/// Decides where to listen.
pub struct Watch {
    devices: IMMDeviceEnumerator,
    looked: Option<Instant>,
    /// When a program last sent an output more channels than process loopback gets from it.
    folded: Option<Instant>,
    source: Source,
    /// The output's volume, when Windows applies it before Lumen hears the sound.
    volume: Option<IAudioEndpointVolume>,
    /// Listening to the output failed: not tried again.
    given_up: bool,
}

impl Watch {
    pub fn new() -> windows::core::Result<Watch> {
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Watch { devices, looked: None, folded: None, source: Source::Programs, volume: None, given_up: false })
    }

    /// Where to listen now. Cheap to ask often.
    pub fn look(&mut self) -> &Source {
        if !self.given_up && self.looked.is_none_or(|looked| looked.elapsed() >= LOOK_EVERY) {
            self.looked = Some(Instant::now());
            (self.source, self.volume) = self.choose().unwrap_or_else(|error| {
                log::debug!("Could not look at what the programs play: {error}");
                (Source::Programs, None)
            });
        }
        &self.source
    }

    /// By how much to raise what is heard there, so the phone has a volume of its own. To be asked for every piece of
    /// sound: with an old answer, turning the PC up would be very loud on the phone.
    pub fn gain(&self) -> f32 {
        let level = self.volume.as_ref().and_then(|volume| unsafe { volume.GetMasterVolumeLevel() }.ok());
        level.map_or(1.0, undo)
    }

    /// The output can't be listened to: from now on it is the programs.
    pub fn give_up(&mut self) {
        (self.source, self.volume, self.given_up) = (Source::Programs, None, true);
    }

    fn choose(&mut self) -> windows::core::Result<(Source, Option<IAudioEndpointVolume>)> {
        const PROGRAMS: (Source, Option<IAudioEndpointVolume>) = (Source::Programs, None);
        unsafe {
            let device = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let mut folded = false;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for index in 0..sessions.GetCount()? {
                let session = sessions.GetSession(index)?;
                // Lumen listening to the output shows up as a session of its own.
                let own = session.cast::<IAudioSessionControl2>()?.GetProcessId()? == std::process::id();
                if own || session.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let meter: IAudioMeterInformation = session.cast()?;
                let mut peaks = vec![0f32; meter.GetMeteringChannelCount()? as usize];
                meter.GetChannelsPeakValues(&mut peaks)?;
                folded |= peaks.iter().skip(2).any(|peak| *peak >= SILENCE);
            }
            if folded {
                self.folded = Some(Instant::now());
            }
            // While a phone's own sound plays in a Lumen window, listening to the output would send it back to the phone.
            if heard_within(OWN_SOUND) || !self.folded.is_some_and(|folded| folded.elapsed() < KEEP) || mixes(&device)? > 2 {
                return Ok(PROGRAMS);
            }
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let hardware = volume.QueryHardwareSupport()?;
            if hardware & HARDWARE_MUTE == 0 && volume.GetMute()?.as_bool() {
                return Ok(PROGRAMS);
            }
            let id = device.GetId()?;
            let name = id.to_hstring();
            CoTaskMemFree(Some(id.0.cast()));
            Ok((Source::Output(name), (hardware & HARDWARE_VOLUME == 0).then_some(volume)))
        }
    }
}

/// What makes up for a volume of `decibels`, up to a hundredfold.
fn undo(decibels: f32) -> f32 {
    10f32.powf(-decibels.clamp(-40.0, 0.0) / 20.0)
}

/// How many channels Windows mixes for `device`.
fn mixes(device: &IMMDevice) -> windows::core::Result<u16> {
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = client.GetMixFormat()?;
        let channels = (*format).nChannels;
        CoTaskMemFree(Some(format.cast()));
        Ok(channels)
    }
}

pub enum Frames<'a> {
    Sound(&'a [Frame]),
    /// This many frames of silence.
    Silence(usize),
}

pub struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: HANDLE,
}

impl Stream {
    pub fn open(source: &Source) -> windows::core::Result<Stream> {
        unsafe {
            let client = match source {
                Source::Programs => programs()?,
                Source::Output(id) => {
                    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                    devices.GetDevice(id)?.Activate(CLSCTX_ALL, None)?
                }
            };
            // Windows converts the mix to this, whatever each device runs at.
            let block = size_of::<Frame>() as u16;
            let format = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: WAVE_FORMAT_EXTENSIBLE,
                    nChannels: Frame::default().len() as u16,
                    nSamplesPerSec: RATE,
                    nAvgBytesPerSec: RATE * u32::from(block),
                    nBlockAlign: block,
                    wBitsPerSample: 32,
                    cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
                },
                Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
                dwChannelMask: SEVEN_ONE,
                SubFormat: FLOAT,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, (&raw const format).cast(), None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            let ready = CreateEventW(None, false, false, None)?;
            let stream = Stream { client, capture, ready };
            stream.client.SetEventHandle(ready)?;
            stream.client.Start()?;
            Ok(stream)
        }
    }

    /// Waits until there is sound to read, or a moment has passed: nothing may play, and someone has to look
    /// whether anyone still listens.
    pub fn wait(&self) {
        unsafe {
            WaitForSingleObject(self.ready, 50);
        }
    }

    /// Hands the next captured packet to `take`. None when there is none left.
    pub fn read(&self, take: impl FnOnce(Frames)) -> windows::core::Result<Option<()>> {
        unsafe {
            if self.capture.GetNextPacketSize()? == 0 {
                return Ok(None);
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
            self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            if frames > 0 {
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    take(Frames::Silence(frames as usize));
                } else {
                    // SAFETY: WASAPI gives `frames` frames in the format asked for, valid until ReleaseBuffer.
                    take(Frames::Sound(std::slice::from_raw_parts(data as *const Frame, frames as usize)));
                }
            }
            self.capture.ReleaseBuffer(frames)?;
            Ok((frames > 0).then_some(()))
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
            let _ = CloseHandle(self.ready);
        }
    }
}

/// Opens the sound of every program but this one.
fn programs() -> windows::core::Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Never dropped as a PROPVARIANT: that would free `params`, which lives here.
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB { cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: (&raw mut params).cast() },
                },
            }),
        },
    });
    let (sender, receiver) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(sender).into();
    unsafe {
        let _operation = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*variant), &handler)?;
        let result = receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| windows::core::Error::new(windows::Win32::Foundation::ERROR_TIMEOUT.to_hresult(), "Windows did not answer"))?;
        result?.cast()
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<windows::core::Result<IUnknown>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let result = operation.ok().and_then(|operation| unsafe {
            let mut result = HRESULT(0);
            let mut interface = None;
            operation.GetActivateResult(&mut result, &mut interface)?;
            result.ok()?;
            interface.ok_or_else(|| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "no audio interface"))
        });
        let _ = self.0.send(result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_software_volume_is_undone() {
        assert_eq!(undo(0.0), 1.0);
        assert!((undo(-10.5) - 3.35).abs() < 0.01);
        assert!((undo(-96.0) - 100.0).abs() < 0.01, "an output turned all the way down does not become noise");
    }
}
