//! Plays the phone's sound on this PC's speakers (the queue itself is in lumen-kit).

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
pub use lumen_kit::sound::Player;
use lumen_kit::sound::RATE;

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
                move |out: &mut [f32], _| playing.fill(out, channels as usize, &mut ramp),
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
