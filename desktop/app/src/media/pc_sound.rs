//! Captures what this PC plays, for a phone that acts as its speaker: every program except Lumen itself, so a phone
//! whose own sound plays in a Lumen window does not hear itself back. Nothing changes in Windows' sound settings: the
//! PC keeps playing to its own device too. Where the sound comes from is in `loopback`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_kit::sound::{Encoder, Frame, Layout, BLOCK_FRAMES, SILENCE};
use tokio::sync::broadcast;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use super::loopback::{Frames, Source, Stream, Watch};

/// Blocks of [`BLOCK_FRAMES`] in a second.
const PER_SECOND: u32 = 50;
/// After this much silence nothing is sent until there is sound again.
const QUIET_AFTER: u32 = PER_SECOND;
/// Sound that needed fewer channels for this long is sent with fewer. The phone may have to open its output again
/// for that, so a film does not go back and forth.
const NARROW_AFTER: u32 = 60 * PER_SECOND;
/// How often capture is started again after Windows stopped it, before giving up.
const RESTARTS: u32 = 5;

/// Bits per second for a phone that may play on good headphones or loudspeakers. No picture needs the room.
fn bitrate(layout: Layout) -> i32 {
    match layout {
        Layout::Stereo => 256_000,
        Layout::FiveOne => 512_000,
        Layout::SevenOne => 640_000,
    }
}

/// What a listener gets.
#[derive(Clone, Debug)]
pub enum Heard {
    /// 20 ms of sound: one Opus packet, in base64 as the link carries it, and how many channels it has.
    Sound { data: Arc<str>, channels: u8 },
    /// This PC's sound can't be captured.
    Failed,
}

/// This PC's sound, captured while anyone listens.
pub struct PcSound {
    /// For phones that take every channel.
    surround: broadcast::Sender<Heard>,
    /// For phones that only know stereo.
    stereo: broadcast::Sender<Heard>,
    running: Mutex<bool>,
}

impl PcSound {
    pub fn new() -> Arc<PcSound> {
        // 16 packets are 320 ms: a listener further behind than that skips ahead.
        Arc::new(PcSound { surround: broadcast::channel(16).0, stereo: broadcast::channel(16).0, running: Mutex::new(false) })
    }

    /// Starts listening, with every channel or in stereo. Capture starts with the first listener and stops after the
    /// last one leaves.
    pub fn listen(self: &Arc<Self>, surround: bool) -> broadcast::Receiver<Heard> {
        let mut running = self.running.lock().unwrap();
        let receiver = if surround { self.surround.subscribe() } else { self.stereo.subscribe() };
        if !*running {
            let this = Arc::clone(self);
            match std::thread::Builder::new().name("pc sound".into()).spawn(move || this.run()) {
                Ok(_) => *running = true,
                Err(error) => {
                    log::warn!("This PC's sound can't be captured: {error}");
                    self.fail();
                }
            }
        }
        receiver
    }

    fn fail(&self) {
        for listeners in [&self.surround, &self.stereo] {
            let _ = listeners.send(Heard::Failed);
        }
    }

    /// Whether the last listener left. Capture then counts as stopped, so the next listener starts it again.
    fn done(&self) -> bool {
        let mut running = self.running.lock().unwrap();
        if self.surround.receiver_count() + self.stereo.receiver_count() == 0 {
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
                        self.fail();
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
        let no_encoder = || windows::core::Error::new(E_FAIL, "no Opus encoder");
        let mut watch = Watch::new()?;
        let mut source = Source::Programs;
        let mut stream = Stream::open(&source)?;
        let mut blocks = Blocks::new().ok_or_else(no_encoder)?;
        log::info!("Capturing this PC's sound");
        while !self.done() {
            let wanted = watch.look();
            if *wanted != source {
                let wanted = wanted.clone();
                match Stream::open(&wanted) {
                    Ok(opened) => {
                        log::info!("Listening to {}", if wanted == Source::Programs { "the programs" } else { "the output: its driver mixes surround sound down" });
                        (stream, source) = (opened, wanted);
                    }
                    Err(error) if wanted == Source::Programs => return Err(error),
                    Err(error) => {
                        log::warn!("The output can't be listened to: {error}");
                        watch.give_up();
                    }
                }
                continue;
            }
            stream.wait();
            let (surround, stereo) = (self.surround.receiver_count() > 0, self.stereo.receiver_count() > 0);
            while let Some(()) = stream.read(|frames| {
                blocks.push(frames, watch.gain(), surround, stereo, |to, layout, packet| {
                    let data: Arc<str> = lumen_link::message::base64::encode(&packet).into();
                    let heard = Heard::Sound { data, channels: layout.channels() as u8 };
                    if to != To::Stereo {
                        let _ = self.surround.send(heard.clone());
                    }
                    if to != To::Surround {
                        let _ = self.stereo.send(heard);
                    }
                })
            })? {}
        }
        log::info!("No one listens to this PC's sound any more");
        Ok(())
    }
}

/// Who a packet is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum To {
    Everyone,
    Surround,
    Stereo,
}

/// Cuts captured sound into packets with the channels it needs, and leaves out long silence.
struct Blocks {
    /// For stereo sound, and for listeners who only take that.
    stereo: Encoder,
    /// While the sound has more channels and someone takes them.
    surround: Option<Encoder>,
    pending: Vec<Frame>,
    /// Blocks of silence in a row.
    quiet: u32,
    layout: Layout,
    /// How many blocks in a row needed less than `layout`, and the most any of them needed.
    narrower: (u32, Layout),
}

impl Blocks {
    fn new() -> Option<Blocks> {
        Some(Blocks {
            stereo: Encoder::new(Layout::Stereo, bitrate(Layout::Stereo))?,
            surround: None,
            pending: Vec::with_capacity(BLOCK_FRAMES * 4),
            // Silent until something plays.
            quiet: u32::MAX,
            layout: Layout::Stereo,
            narrower: (0, Layout::Stereo),
        })
    }

    /// Takes captured `frames`, raised by `gain`, for listeners who take `surround` sound and for those who take
    /// `stereo`.
    fn push(&mut self, frames: Frames, gain: f32, surround: bool, stereo: bool, mut send: impl FnMut(To, Layout, Vec<u8>)) {
        match frames {
            Frames::Sound(frames) => self.pending.extend(frames.iter().map(|frame| frame.map(|sample| sample * gain))),
            Frames::Silence(count) => self.pending.resize(self.pending.len() + count, Frame::default()),
        }
        let pending = std::mem::take(&mut self.pending);
        let blocks = pending.chunks_exact(BLOCK_FRAMES);
        self.pending.extend_from_slice(blocks.remainder());
        for block in blocks {
            self.quiet = if block.iter().flatten().all(|sample| sample.abs() < SILENCE) { self.quiet.saturating_add(1) } else { 0 };
            self.follow(Layout::needed(block));
            if self.quiet >= QUIET_AFTER {
                continue;
            }
            if self.layout == Layout::Stereo {
                self.surround = None;
                if let Some(packet) = self.stereo.encode_frames(block) {
                    send(To::Everyone, Layout::Stereo, packet);
                }
                continue;
            }
            if surround {
                if self.surround.as_ref().is_none_or(|encoder| encoder.layout() != self.layout) {
                    self.surround = Encoder::new(self.layout, bitrate(self.layout));
                }
                if let Some(packet) = self.surround.as_mut().and_then(|encoder| encoder.encode_frames(block)) {
                    send(To::Surround, self.layout, packet);
                }
            }
            if stereo {
                if let Some(packet) = self.stereo.encode_frames(block) {
                    send(To::Stereo, Layout::Stereo, packet);
                }
            }
        }
    }

    /// Takes more channels as soon as they are heard, and fewer once the others have been silent for long.
    fn follow(&mut self, needed: Layout) {
        let (blocks, most) = self.narrower;
        let (blocks, most) = (blocks + 1, most.max(needed));
        let next = if needed >= self.layout {
            needed
        } else if blocks >= NARROW_AFTER {
            most
        } else {
            self.narrower = (blocks, most);
            return;
        };
        self.narrower = (0, Layout::Stereo);
        if next != self.layout {
            log::info!("This PC plays {} channels", next.channels());
            self.layout = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` frames with sound on these channels.
    fn sound(count: usize, channels: &[usize]) -> Vec<Frame> {
        let mut frame = Frame::default();
        for channel in channels {
            frame[*channel] = 0.2;
        }
        vec![frame; count]
    }

    /// Who got how many channels, packet by packet.
    fn packets(blocks: &mut Blocks, frames: Frames, surround: bool, stereo: bool) -> Vec<(To, usize)> {
        let mut sent = Vec::new();
        blocks.push(frames, 1.0, surround, stereo, |to, layout, _| sent.push((to, layout.channels())));
        sent
    }

    #[test]
    fn sound_is_cut_into_whole_packets() {
        let mut blocks = Blocks::new().unwrap();
        let samples = sound(480, &[0, 1]);
        assert!(packets(&mut blocks, Frames::Sound(&samples), true, true).is_empty(), "10 ms wait for the next 10");
        assert_eq!(packets(&mut blocks, Frames::Sound(&samples), true, true), [(To::Everyone, 2)]);
        assert_eq!(packets(&mut blocks, Frames::Sound(&sound(2400, &[0, 1])), true, true).len(), 2);
        assert_eq!(blocks.pending.len(), 480);
    }

    #[test]
    fn nothing_is_sent_while_the_pc_is_silent() {
        let mut blocks = Blocks::new().unwrap();
        let count = |blocks: &mut Blocks, frames: Frames| packets(blocks, frames, true, false).len();
        assert_eq!(count(&mut blocks, Frames::Silence(BLOCK_FRAMES * 10)), 0, "silent from the start");
        assert_eq!(count(&mut blocks, Frames::Sound(&sound(BLOCK_FRAMES, &[0]))), 1);
        // A second of silence still goes, so a pause in speech does not stop the stream.
        assert_eq!(count(&mut blocks, Frames::Silence(BLOCK_FRAMES * 200)), 49);
        assert_eq!(count(&mut blocks, Frames::Sound(&sound(BLOCK_FRAMES, &[2]))), 1, "sound in any channel counts");
    }

    #[test]
    fn each_listener_gets_the_channels_it_can_take() {
        let mut blocks = Blocks::new().unwrap();
        let film = sound(BLOCK_FRAMES, &[0, 1, 2, 4]);
        assert_eq!(packets(&mut blocks, Frames::Sound(&film), true, true), [(To::Surround, 6), (To::Stereo, 2)]);
        assert_eq!(packets(&mut blocks, Frames::Sound(&film), false, true), [(To::Stereo, 2)]);
        assert_eq!(packets(&mut blocks, Frames::Sound(&sound(BLOCK_FRAMES, &[4, 6])), true, false), [(To::Surround, 8)]);
    }

    #[test]
    fn a_quiet_scene_keeps_its_channels_and_music_after_a_film_drops_them() {
        let mut blocks = Blocks::new().unwrap();
        blocks.follow(Layout::SevenOne);
        for _ in 1..NARROW_AFTER {
            blocks.follow(Layout::Stereo);
        }
        assert_eq!(blocks.layout, Layout::SevenOne);
        blocks.follow(Layout::SevenOne);
        // 5.1 now and then for a minute: down to 5.1, not to stereo and up again.
        for block in 0..NARROW_AFTER {
            assert_eq!(blocks.layout, Layout::SevenOne);
            blocks.follow(if block == 7 { Layout::FiveOne } else { Layout::Stereo });
        }
        assert_eq!(blocks.layout, Layout::FiveOne);
        for _ in 0..NARROW_AFTER {
            blocks.follow(Layout::Stereo);
        }
        assert_eq!(blocks.layout, Layout::Stereo);
    }

    /// Needs a PC that can play sound, so it runs only when asked: cargo test -p lumen-desktop -- --ignored
    #[test]
    #[ignore]
    fn captures_this_pc() {
        let sound = PcSound::new();
        let mut heard = sound.listen(true);
        let player = lumen_kit::sound::Player::new();
        let (mut count, mut widest, mut loudest) = (0, 0, Frame::default());
        let mut ramp = 1.0;
        let end = Instant::now() + Duration::from_secs(4);
        while Instant::now() < end {
            while let Ok(item) = heard.try_recv() {
                let Heard::Sound { data, channels } = item else { panic!("capture failed") };
                widest = widest.max(channels);
                player.push(Layout::from_channels(channels.into()).unwrap(), &lumen_link::message::base64::decode(&data).unwrap());
                count += 1;
                let mut out = vec![0f32; BLOCK_FRAMES * loudest.len()];
                player.fill(&mut out, loudest.len(), &mut ramp);
                for (at, sample) in out.iter().enumerate() {
                    let channel = &mut loudest[at % 8];
                    *channel = channel.max(sample.abs());
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("{count} packets in 4 s, up to {widest} channels, loudest sample of each {loudest:.5?}");
        drop(heard);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!*sound.running.lock().unwrap(), "capture goes on with no one listening");
    }
}
