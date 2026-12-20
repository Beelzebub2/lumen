//! Captures what this PC plays, for a phone that acts as its speaker. Windows hands over the mix of every program
//! except Lumen itself ("process loopback"), so a phone whose own sound plays in a Lumen window does not hear
//! itself back, and nothing changes in Windows' sound settings: the PC keeps playing to its own device too.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_kit::sound::{Encoder, BLOCK_FRAMES, CHANNELS, RATE};
use tokio::sync::broadcast;
use windows::core::{implement, IUnknown, Interface, Ref, HRESULT};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, BLOB, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;

const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
/// The capture buffer, in 100 ns units: 100 ms, so a busy PC does not lose sound.
const BUFFER: i64 = 1_000_000;
/// After this much silence nothing is sent until there is sound again.
const QUIET_AFTER: Duration = Duration::from_secs(1);
/// Below this a sample is silence (about -100 dB).
const SILENCE: f32 = 1e-5;
/// How often capture is started again after Windows stopped it, before giving up.
const RESTARTS: u32 = 5;

/// What a listener gets.
#[derive(Clone, Debug)]
pub enum Heard {
    /// 20 ms of sound: one Opus packet, in base64 as the link carries it.
    Sound(Arc<str>),
    /// This PC's sound can't be captured.
    Failed,
}

/// This PC's sound, captured while anyone listens.
pub struct PcSound {
    packets: broadcast::Sender<Heard>,
    running: Mutex<bool>,
}

impl PcSound {
    pub fn new() -> Arc<PcSound> {
        // 16 packets are 320 ms: a listener further behind than that skips ahead.
        Arc::new(PcSound { packets: broadcast::channel(16).0, running: Mutex::new(false) })
    }

    /// Starts listening. Capture starts with the first listener and stops after the last one leaves.
    pub fn listen(self: &Arc<Self>) -> broadcast::Receiver<Heard> {
        let mut running = self.running.lock().unwrap();
        let receiver = self.packets.subscribe();
        if !*running {
            let this = Arc::clone(self);
            match std::thread::Builder::new().name("pc sound".into()).spawn(move || this.run()) {
                Ok(_) => *running = true,
                Err(error) => {
                    log::warn!("This PC's sound can't be captured: {error}");
                    let _ = self.packets.send(Heard::Failed);
                }
            }
        }
        receiver
    }

    /// Whether the last listener left. Capture then counts as stopped, so the next listener starts it again.
    fn done(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        if self.packets.receiver_count() == 0 {
            *running = false;
        }
        !*running
    }

    fn run(&self) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let mut restarts = 0;
        loop {
            let started = Instant::now();
            match self.capture() {
                Ok(()) => break,
                Err(error) => {
                    log::warn!("Capturing this PC's sound stopped: {error}");
                    // Long enough ago that this is a new trouble, not the same one again.
                    restarts = if started.elapsed() > Duration::from_secs(30) { 0 } else { restarts + 1 };
                    if restarts >= RESTARTS {
                        *self.running.lock().unwrap() = false;
                        let _ = self.packets.send(Heard::Failed);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    if self.done() {
                        break;
                    }
                }
            }
        }
        unsafe { CoUninitialize() };
    }

    /// Captures until no one listens.
    fn capture(&self) -> windows::core::Result<()> {
        let stream = Stream::open()?;
        let Some(encoder) = Encoder::new() else {
            return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "no Opus encoder"));
        };
        log::info!("Capturing this PC's sound");
        let mut blocks = Blocks::new(encoder);
        while !self.done() {
            stream.wait();
            while let Some(()) = stream.read(|frames| {
                blocks.push(frames, |packet| {
                    let data: Arc<str> = lumen_link::message::base64::encode(&packet).into();
                    let _ = self.packets.send(Heard::Sound(data));
                })
            })? {}
        }
        log::info!("No one listens to this PC's sound any more");
        Ok(())
    }
}

/// Cuts captured sound into packets, and leaves out long silence.
struct Blocks {
    encoder: Encoder,
    pending: Vec<f32>,
    /// Blocks of silence in a row.
    quiet: u32,
}

impl Blocks {
    fn new(encoder: Encoder) -> Blocks {
        // Silent until something plays.
        Blocks { encoder, pending: Vec::with_capacity(BLOCK_FRAMES * CHANNELS * 4), quiet: u32::MAX }
    }

    fn push(&mut self, frames: Frames, mut send: impl FnMut(Vec<u8>)) {
        match frames {
            Frames::Sound(samples) => self.pending.extend_from_slice(samples),
            Frames::Silence(count) => self.pending.resize(self.pending.len() + count * CHANNELS, 0.0),
        }
        const BLOCK: usize = BLOCK_FRAMES * CHANNELS;
        let whole = self.pending.len() / BLOCK * BLOCK;
        for block in self.pending[..whole].chunks_exact(BLOCK) {
            if block.iter().all(|sample| sample.abs() < SILENCE) {
                self.quiet = self.quiet.saturating_add(1);
            } else {
                self.quiet = 0;
            }
            if self.quiet < QUIET_AFTER.as_millis() as u32 / 20 {
                if let Some(packet) = self.encoder.encode_float(block) {
                    send(packet);
                }
            }
        }
        self.pending.drain(..whole);
    }
}

enum Frames<'a> {
    /// Interleaved stereo samples.
    Sound(&'a [f32]),
    /// This many frames of silence.
    Silence(usize),
}

struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    ready: HANDLE,
}

impl Stream {
    fn open() -> windows::core::Result<Stream> {
        unsafe {
            let client = activate()?;
            // Windows converts the mix to this, whatever each device runs at.
            let block = (CHANNELS * size_of::<f32>()) as u16;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: CHANNELS as u16,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            let ready = CreateEventW(None, false, false, None)?;
            let stream = Stream { client, capture, ready };
            stream.client.SetEventHandle(ready)?;
            stream.client.Start()?;
            Ok(stream)
        }
    }

    /// Waits until there is sound to read, or a moment has passed.
    fn wait(&self) {
        unsafe {
            if WaitForSingleObject(self.ready, 100) != WAIT_OBJECT_0 {
                // Nothing plays; look again whether anyone still listens.
            }
        }
    }

    /// Hands the next captured packet to `take`. None when there is none left.
    fn read(&self, take: impl FnOnce(Frames)) -> windows::core::Result<Option<()>> {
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
                    take(Frames::Sound(std::slice::from_raw_parts(data as *const f32, frames as usize * CHANNELS)));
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
fn activate() -> windows::core::Result<IAudioClient> {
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

    fn packets(blocks: &mut Blocks, frames: Frames) -> usize {
        let mut count = 0;
        blocks.push(frames, |_| count += 1);
        count
    }

    #[test]
    fn sound_is_cut_into_whole_packets() {
        let mut blocks = Blocks::new(Encoder::new().unwrap());
        let samples = vec![0.2f32; 480 * CHANNELS];
        assert_eq!(packets(&mut blocks, Frames::Sound(&samples)), 0, "10 ms wait for the next 10");
        assert_eq!(packets(&mut blocks, Frames::Sound(&samples)), 1);
        assert_eq!(packets(&mut blocks, Frames::Sound(&vec![0.2f32; 2400 * CHANNELS])), 2);
        assert_eq!(blocks.pending.len(), 480 * CHANNELS);
    }

    #[test]
    fn nothing_is_sent_while_the_pc_is_silent() {
        let mut blocks = Blocks::new(Encoder::new().unwrap());
        assert_eq!(packets(&mut blocks, Frames::Silence(BLOCK_FRAMES * 10)), 0, "silent from the start");
        assert_eq!(packets(&mut blocks, Frames::Sound(&vec![0.1f32; BLOCK_FRAMES * CHANNELS])), 1);
        // A second of silence still goes, so a pause in speech does not stop the stream.
        assert_eq!(packets(&mut blocks, Frames::Silence(BLOCK_FRAMES * 200)), 49);
        assert_eq!(packets(&mut blocks, Frames::Sound(&vec![0.1f32; BLOCK_FRAMES * CHANNELS])), 1);
    }

    /// Needs a PC that can play sound, so it runs only when asked: cargo test -p lumen-desktop -- --ignored
    #[test]
    #[ignore]
    fn captures_this_pc() {
        let sound = PcSound::new();
        let mut heard = sound.listen();
        let player = lumen_kit::sound::Player::new();
        let (mut count, mut loudest) = (0, 0f32);
        let mut ramp = 1.0;
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end {
            while let Ok(item) = heard.try_recv() {
                let Heard::Sound(data) = item else { panic!("capture failed") };
                player.push(&lumen_link::message::base64::decode(&data).unwrap());
                count += 1;
                let mut out = [0f32; BLOCK_FRAMES * CHANNELS];
                player.fill(&mut out, CHANNELS, &mut ramp);
                loudest = out.iter().fold(loudest, |most, sample| most.max(sample.abs()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("{count} packets in 4 s, loudest sample {loudest:.5}");
        drop(heard);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!*sound.running.lock().unwrap(), "capture goes on with no one listening");
    }
}
