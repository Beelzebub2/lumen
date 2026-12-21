//! The phone as a linked PC's speaker: the PC's sound arrives over the link (`Message::Sound`) and plays here, on
//! whatever the phone plays music on. Android's side is SpeakerService: it keeps Lumen running in the background,
//! shows the notification with Stop, and follows Android's rules about who may play (a call mutes the PC).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JValue};
use jni::sys::jboolean;
use jni::JNIEnv;
use lumen_kit::sound::{Player, CHANNELS, RATE};
use lumen_link::Message;
use ndk::audio::{
    AudioAllowedCapturePolicy, AudioCallbackResult, AudioContentType, AudioDirection, AudioFormat, AudioPerformanceMode, AudioSharingMode,
    AudioStream, AudioStreamBuilder, AudioUsage,
};

use crate::core::{self, Core, Out, SpeakerPc};
use crate::jvm;
use crate::ui::Speaking;

/// After this long without a packet the PC is silent: the audio output and the locks rest until there is sound.
const REST_AFTER: Duration = Duration::from_secs(10);
/// A PC whose link dropped has this long to come back before the phone stops being its speaker.
const WAIT_FOR_PC: Duration = Duration::from_secs(90);
/// How long the question whether to play stays open before the PC stops sending.
const WAIT_FOR_TAP: Duration = Duration::from_secs(120);

struct Playing {
    /// The link the sound comes over; a PC that links again has a new one.
    link: u64,
    pc: String,
    name: String,
    player: Arc<Player>,
    /// Open once SpeakerService runs.
    output: Option<Output>,
    resting: bool,
    last_packet: Instant,
    since: Instant,
    /// When the link dropped.
    lost: Option<Instant>,
    /// Android is giving the sound to something else, such as a call.
    held: bool,
}

static PLAYING: Mutex<Option<Playing>> = Mutex::new(None);

/// What Bridge.startSpeaker answers.
const STARTED: i32 = 1;
const ASKED: i32 = 2;

/// A PC's sound follows on `link`. False when this phone won't play it.
pub fn start(core: &'static Core, link: u64, pc: &str, name: &str) -> bool {
    if !core.store.get().speaker {
        return false;
    }
    let replaced = {
        let mut playing = PLAYING.lock().unwrap();
        if let Some(playing) = playing.as_mut().filter(|playing| playing.pc == pc) {
            playing.link = link;
            playing.lost = None;
            playing.last_packet = Instant::now();
            playing.player.clear();
            show(core, playing);
            return true;
        }
        playing.replace(Playing {
            link,
            pc: pc.into(),
            name: name.into(),
            player: if core.state().linked.iter().any(|p| p.link == link && p.remote) {
                Player::remote_speaker()
            } else {
                Player::patient()
            },
            output: None,
            resting: false,
            last_packet: Instant::now(),
            since: Instant::now(),
            lost: None,
            held: false,
        })
    };
    if let Some(old) = &replaced {
        // One PC at a time: the newest one plays.
        tell(core, &old.pc, false);
    }
    let answer = start_service(name);
    let speaking = match answer {
        Some(STARTED) => Speaking::Playing,
        Some(ASKED) => Speaking::NeedsTap,
        _ => {
            log::warn!("Android does not let this phone play {name}'s sound");
            PLAYING.lock().unwrap().take();
            core.change(|state| state.speaker = None);
            return false;
        }
    };
    log::info!("This phone is {name}'s speaker ({speaking:?})");
    core.change(|state| state.speaker = Some(SpeakerPc { pc: pc.into(), name: name.into(), speaking }));
    if replaced.is_none() {
        core.runtime.spawn(watch(core));
    }
    true
}

/// Starts SpeakerService, which answers with `speakerReady` once sound may play.
fn start_service(name: &str) -> Option<i32> {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let name = env.new_string(name)?;
        env.call_static_method(class, "startSpeaker", "(Ljava/lang/String;)I", &[JValue::Object(&name)])?.i()
    })
}

/// The person tapped Play in Lumen: with Lumen on screen, Android allows it.
pub fn play_now() {
    let name = PLAYING.lock().unwrap().as_ref().map(|playing| playing.name.clone());
    if let Some(name) = name {
        start_service(&name);
    }
}

/// 20 ms of the PC's sound arrived on `link`.
pub fn push(link: u64, packet: &[u8]) {
    let mut playing = PLAYING.lock().unwrap();
    let Some(playing) = playing.as_mut().filter(|playing| playing.link == link) else { return };
    playing.last_packet = Instant::now();
    if playing.output.is_none() {
        return;
    }
    playing.player.push(packet);
    if playing.resting {
        playing.rest(false);
    }
}

/// The PC stopped sending its sound on `link`.
pub fn stopped(core: &'static Core, link: u64) {
    if PLAYING.lock().unwrap().as_ref().is_some_and(|playing| playing.link == link) {
        end(core, false);
    }
}

/// `link` dropped; its PC may come back.
pub fn lost(core: &Core, link: u64) {
    let mut playing = PLAYING.lock().unwrap();
    if let Some(playing) = playing.as_mut().filter(|playing| playing.link == link) {
        playing.lost = Some(Instant::now());
        show(core, playing);
    }
}

/// The person, or Android, ended it on this phone.
pub fn stop(core: &Core) {
    end(core, true);
}

/// Asks a linked PC for its sound, or tells it to stop.
pub fn tell(core: &Core, pc: &str, on: bool) {
    let _ = core.link_out.send(Out { to: Some(pc.to_string()), ..Out::new(Message::Speaker { on }) });
}

fn end(core: &Core, tell_pc: bool) {
    let Some(playing) = PLAYING.lock().unwrap().take() else { return };
    log::info!("This phone is no longer {}'s speaker", playing.name);
    if tell_pc {
        tell(core, &playing.pc, false);
    }
    // Closes the audio output before the service goes.
    drop(playing);
    jvm::call("stopSpeaker", "()V", &[]);
    core.change(|state| state.speaker = None);
}

/// Brings the notification and Lumen's own screen up to date.
fn show(core: &Core, playing: &Playing) {
    let speaking = match (playing.lost, &playing.output) {
        (Some(_), _) => Speaking::Waiting,
        (None, None) => Speaking::NeedsTap,
        (None, Some(_)) if playing.held => Speaking::Held,
        (None, Some(_)) => Speaking::Playing,
    };
    let (pc, name) = (playing.pc.clone(), playing.name.clone());
    let text = speaking.describe(&name);
    core.change(|state| state.speaker = Some(SpeakerPc { pc, name, speaking }));
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let text = env.new_string(&text)?;
        env.call_static_method(class, "describeSpeaker", "(Ljava/lang/String;)V", &[JValue::Object(&text)])?;
        Ok(())
    });
}

/// Once a second while a PC plays here: opens the output again after the phone changed what it plays on
/// (headphones, Bluetooth), rests while the PC is silent, and gives up on a PC that does not come back.
async fn watch(core: &'static Core) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (gone, unanswered) = {
            let mut playing = PLAYING.lock().unwrap();
            let Some(playing) = playing.as_mut() else { return };
            if playing.player.is_broken() {
                playing.output = None;
                playing.open();
            }
            if !playing.resting && playing.output.is_some() && playing.last_packet.elapsed() > REST_AFTER {
                playing.rest(true);
            }
            let unanswered = playing.output.is_none() && !playing.player.is_broken() && playing.since.elapsed() > WAIT_FOR_TAP;
            (playing.lost.is_some_and(|lost| lost.elapsed() > WAIT_FOR_PC), unanswered)
        };
        if gone || unanswered {
            end(core, unanswered);
            return;
        }
    }
}

impl Playing {
    fn open(&mut self) {
        match Output::open(&self.player) {
            Ok(output) => {
                self.output = Some(output);
                self.resting = false;
            }
            // `watch` tries again in a second.
            Err(error) => {
                log::warn!("No audio output: {error}");
                self.player.set_broken(true);
            }
        }
    }

    fn rest(&mut self, resting: bool) {
        self.resting = resting;
        if let Some(output) = &self.output {
            let result = if resting { output.0.request_pause() } else { output.0.request_start() };
            if let Err(error) = result {
                log::warn!("Audio output did not {}: {error}", if resting { "pause" } else { "go on" });
                self.player.set_broken(true);
            }
        }
        jvm::call("speakerAwake", "(Z)V", &[JValue::Bool(!resting as u8)]);
    }
}

/// The phone's audio output; dropping it closes it.
struct Output(AudioStream);

// AAudio streams may be used from any thread; the crate leaves them unmarked. Lumen uses this one behind PLAYING's
// lock, and its callback touches only the Player.
unsafe impl Send for Output {}

impl Output {
    fn open(player: &Arc<Player>) -> Result<Output, String> {
        player.set_broken(false);
        let (playing, failed) = (Arc::clone(player), Arc::clone(player));
        let mut ramp = 0f32;
        let stream = AudioStreamBuilder::new()
            .map_err(|error| error.to_string())?
            .direction(AudioDirection::Output)
            .format(AudioFormat::PCM_Float)
            .sample_rate(RATE as i32)
            .channel_count(CHANNELS as i32)
            .sharing_mode(AudioSharingMode::Shared)
            .performance_mode(AudioPerformanceMode::LowLatency)
            .usage(AudioUsage::Media)
            .content_type(AudioContentType::Music)
            // Sharing the phone's screen sends its sound too: the PC must not hear itself back.
            .allowed_capture_policy(AudioAllowedCapturePolicy::AllowCaptureByNone)
            .data_callback(Box::new(move |_, data, frames| {
                // SAFETY: AAudio hands over a buffer of `frames` frames in the format asked for.
                let out = unsafe { std::slice::from_raw_parts_mut(data as *mut f32, frames.max(0) as usize * CHANNELS) };
                playing.fill(out, CHANNELS, &mut ramp);
                AudioCallbackResult::Continue
            }))
            .error_callback(Box::new(move |_, error| {
                log::info!("Audio output ended: {error}");
                failed.set_broken(true);
            }))
            .open_stream()
            .map_err(|error| error.to_string())?;
        stream.request_start().map_err(|error| error.to_string())?;
        log::info!("Playing at {} Hz, {} frames a burst", stream.sample_rate(), stream.frames_per_burst());
        Ok(Output(stream))
    }
}

/// SpeakerService runs in the foreground: sound may play now.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_speakerReady(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    let running = {
        let mut playing = PLAYING.lock().unwrap();
        if let Some(playing) = playing.as_mut() {
            if playing.output.is_none() {
                playing.open();
            }
            show(core, playing);
        }
        playing.is_some()
    };
    if !running {
        // Stopped in the meantime.
        jvm::call("stopSpeaker", "()V", &[]);
    }
}

/// Stop in the notification, or another app took over the sound for good.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_speakerStopped(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        stop(core);
    }
}

/// Something else plays for now, such as a call: muted until it is over.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_speakerHeld(_env: JNIEnv, _class: JClass, held: jboolean) {
    let Some(core) = core::get() else { return };
    let mut playing = PLAYING.lock().unwrap();
    if let Some(playing) = playing.as_mut() {
        playing.held = held != 0;
        playing.player.set_gain(if playing.held { 0.0 } else { 1.0 });
        show(core, playing);
    }
}
