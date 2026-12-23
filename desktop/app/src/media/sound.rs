//! Plays the phone's sound on this PC's speakers (the queue itself is in lumen-kit).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use lumen_kit::sound::{RATE, SILENCE};
pub use lumen_kit::sound::{Layout, Player};

/// When a phone's sound last came out of this PC, in milliseconds since the first time anyone asked.
static HEARD: AtomicU64 = AtomicU64::new(0);

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    // Never 0, which stands for "not yet".
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Whether a phone's sound came out of this PC within the last `time`. On Linux, Lumen's own sound is never captured,
/// so no one asks.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn heard_within(time: Duration) -> bool {
    let heard = HEARD.load(Ordering::Relaxed);
    heard != 0 && now().saturating_sub(heard) < time.as_millis() as u64
}

/// The speaker side; dropping it stops the sound. It lives on the window's thread.
pub struct Output {
    _stream: cpal::Stream,
}

impl Output {
    /// Plays `sound` on the default output device.
    pub fn open(sound: &Arc<Player>) -> Result<Output, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no speakers or headphones")?;
        let channels = device.default_output_config().map(|config| config.channels()).unwrap_or(2).clamp(1, 8);
        let config = cpal::StreamConfig {
            channels,
            sample_rate: RATE,
            buffer_size: cpal::BufferSize::Default,
        };
        sound.set_broken(false);
        let playing = Arc::clone(sound);
        let failed = Arc::clone(sound);
        let mut ramp = 0f32;
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |out: &mut [f32], _| {
                    playing.fill(out, channels as usize, &mut ramp);
                    if out.iter().any(|sample| sample.abs() >= SILENCE) {
                        HEARD.store(now(), Ordering::Relaxed);
                    }
                },
                move |error| {
                    log::warn!("Sound output stopped: {error}");
                    failed.set_broken(true);
                },
                None,
            )
            .map_err(|error| error.to_string())?;
        stream.play().map_err(|error| error.to_string())?;
        log::info!("Playing the phone's sound ({channels} speaker channels)");
        Ok(Output { _stream: stream })
    }
}
