//! The phone as a linked PC's speaker: the PC's sound arrives over the link (`Message::Sound`) and plays here, on
//! whatever the phone plays music on. Android's side is SpeakerService: it keeps Lumen running in the background,
//! shows the notification with Stop, and follows Android's rules about who may play (a call mutes the PC).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString, JValue};
use jni::sys::jboolean;
use jni::JNIEnv;
use lumen_kit::sound::{Layout, Player, BLOCK_FRAMES, RATE};
use lumen_link::Message;

use crate::audio_out::{AudioOut, Wanted};
use crate::core::{self, Core, Out, SpeakerPc};
use crate::glance::{self, Glance, Sound};
use crate::jvm;
use crate::shape::{Samples, Shape};
use crate::ui::Speaking;

/// After this long without a packet the PC is silent: the audio output and the locks rest until there is sound.
const REST_AFTER: Duration = Duration::from_secs(10);
/// A PC whose link dropped has this long to come back before the phone stops being its speaker.
const WAIT_FOR_PC: Duration = Duration::from_secs(90);
/// How long the question whether to play stays open before the PC stops sending.
const WAIT_FOR_TAP: Duration = Duration::from_secs(120);
/// Four packets for surround or when a poor link needs the larger buffer.
const OUTPUT_FRAMES: usize = BLOCK_FRAMES * 4;

struct Playing {
    /// The link the sound comes over; a PC that links again has a new one.
    link: u64,
    pc: String,
    name: String,
    player: Arc<Player>,
    /// The sound comes from another network, where packets arrive less evenly.
    remote: bool,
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
    let remote = core.state().linked.iter().any(|p| p.link == link && p.away);
    let replaced = {
        let mut playing = PLAYING.lock().unwrap();
        if let Some(playing) = playing.as_mut().filter(|playing| playing.pc == pc) {
            playing.link = link;
            playing.lost = None;
            playing.last_packet = Instant::now();
            playing.player.clear();
            playing.player.set_speaker_path(remote);
            let moved = std::mem::replace(&mut playing.remote, remote) != remote;
            if moved && playing.output.take().is_some() {
                // The way there decides how much sound waits in Android.
                let resting = playing.resting;
                playing.open(true);
                if resting {
                    jvm::call("speakerAwake", "(Z)V", &[JValue::Bool(1)]);
                }
            } else if let Some(output) = &mut playing.output {
                output.stream.reset();
            }
            show(core, playing);
            return true;
        }
        let player = Player::patient();
        player.set_speaker_path(remote);
        playing.replace(Playing {
            link,
            pc: pc.into(),
            name: name.into(),
            player,
            remote,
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
    let mix = core::get().is_some_and(|core| core.store.get().speaker_mix);
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let name = env.new_string(name)?;
        env.call_static_method(class, "startSpeaker", "(Ljava/lang/String;Z)I", &[JValue::Object(&name), JValue::Bool(mix as u8)])?.i()
    })
}

/// Applies the audio-mixing setting to a running SpeakerService.
pub fn set_mix(on: bool) {
    jvm::call("speakerMix", "(Z)V", &[JValue::Bool(on as u8)]);
}

/// The person tapped Play in Lumen: with Lumen on screen, Android allows it.
pub fn play_now() {
    let name = PLAYING.lock().unwrap().as_ref().map(|playing| playing.name.clone());
    if let Some(name) = name {
        start_service(&name);
    }
}

/// 20 ms of the PC's sound arrived on `link`, with this many channels.
pub fn push(link: u64, channels: u8, packet: &[u8]) {
    let Some(layout) = Layout::from_channels(channels.into()) else { return };
    let mut playing = PLAYING.lock().unwrap();
    let Some(playing) = playing.as_mut().filter(|playing| playing.link == link) else { return };
    let gap = playing.last_packet.elapsed();
    playing.last_packet = Instant::now();
    if playing.output.is_none() {
        return;
    }
    playing.player.push(layout, packet);
    if playing.resting {
        playing.rest(false);
    }
    if let Some(output) = &mut playing.output {
        if let Err(error) = output.stream.write_ready(&playing.player, gap) {
            log::info!("Audio output ended: {error}");
            playing.player.set_broken(true);
        }
    }
}

/// Whether this phone is the speaker of the PC on `link` now.
pub fn plays_for(link: u64) -> bool {
    PLAYING.lock().unwrap().as_ref().is_some_and(|playing| playing.link == link)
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
/// (headphones, Bluetooth) or the sound got other channels, rests while the PC is silent, and gives up on a PC that
/// does not come back.
async fn watch(core: &'static Core) {
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (gone, unanswered) = {
            let mut playing = PLAYING.lock().unwrap();
            let Some(playing) = playing.as_mut() else { return };
            let open_with = playing.output.as_ref().filter(|_| !playing.resting).map(|output| output.asked);
            let reserve = playing.output.as_ref().is_some_and(|out| out.stream.needs_reserve());
            let disconnected = playing.output.as_ref().is_some_and(|out| out.stream.disconnected());
            if reserve
                || disconnected
                || playing.player.is_broken()
                || open_with.is_some_and(|shape| shape != output_shape(&playing.player))
            {
                playing.output = None;
                playing.open(!reserve);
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
    fn open(&mut self, direct: bool) {
        match Output::open(&self.player, direct && !self.remote) {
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
            let result = if resting { output.stream.pause() } else { output.stream.resume() };
            if let Err(error) = result {
                log::warn!("Audio output did not {}: {error}", if resting { "pause" } else { "go on" });
                self.player.set_broken(true);
            }
        }
        jvm::call("speakerAwake", "(Z)V", &[JValue::Bool(!resting as u8)]);
    }
}

/// What to open the output with for what arrives. Android takes every channel when it can place them around the
/// listener: with spatial audio, or on an HDMI or USB output that has them.
fn output_shape(player: &Player) -> Shape {
    Shape::choose(player.channels(), |channels| {
        jvm::call_int("surroundEncoding", "(I)I", &[JValue::Int(channels as i32)]).and_then(Samples::from_encoding)
    })
}

/// The phone's audio output; dropping it closes it.
struct Output {
    stream: AudioOut,
    /// What it was to be opened with.
    asked: Shape,
}

impl Output {
    fn open(player: &Arc<Player>, direct: bool) -> Result<Output, String> {
        player.set_broken(false);
        let asked = output_shape(player);
        let stream = match Output::stream(player, asked, direct) {
            Err(error) if asked != Shape::STEREO => {
                log::warn!("No output with {asked:?}: {error}");
                Output::stream(player, Shape::STEREO, direct)?
            }
            stream => stream?,
        };
        Ok(Output { stream, asked })
    }

    fn stream(player: &Arc<Player>, shape: Shape, direct: bool) -> Result<AudioOut, String> {
        let (playing, failed) = (Arc::clone(player), Arc::clone(player));
        let mut ramp = 0f32;
        // One packet at a time, so the Player's reserve lasts.
        let buffer = if shape == Shape::STEREO && direct { BLOCK_FRAMES * 2 } else { OUTPUT_FRAMES };
        let wanted = Wanted { shape, rate: RATE, block: BLOCK_FRAMES, buffer, direct };
        AudioOut::open(
            &wanted,
            Box::new(move |out| playing.fill(out, shape.channels, &mut ramp)),
            Box::new(move |error| {
                log::info!("Audio output ended: {error}");
                failed.set_broken(true);
            }),
        )
    }
}

/// A tap on a widget: plays a linked PC's sound here. Returns null once it is on its way, else why it can't.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_playSound<'a>(env: JNIEnv<'a>, _class: JClass<'a>) -> JString<'a> {
    let Some(core) = core::get() else { return JString::default() };
    let view = crate::android::core_view(core);
    let glance = Glance::of(&view);
    if glance.sound == Sound::Away {
        return env.new_string(glance.sound_detail).unwrap_or_default();
    }
    if view.speaker.is_some() {
        play_now();
    } else if let Some(pc) = glance::player(&view) {
        tell(core, &pc.id, true);
    }
    JString::default()
}

/// SpeakerService runs in the foreground: sound may play now.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_speakerReady(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    let running = {
        let mut playing = PLAYING.lock().unwrap();
        if let Some(playing) = playing.as_mut() {
            if playing.output.is_none() {
                playing.open(true);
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

/// The person toggled audio mixing from the speaker notification.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_speakerMixChanged(_env: JNIEnv, _class: JClass, on: jboolean) {
    let Some(core) = core::get() else { return };
    let mix = on != 0;
    if core.store.get().speaker_mix != mix {
        core.change_settings(|settings| settings.speaker_mix = mix);
    }
}
