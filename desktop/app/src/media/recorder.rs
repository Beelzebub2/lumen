//! Records what a phone shares into MP4 files, on a thread of its own. The pictures and sound go in as the phone made
//! them, so nothing gets worse and it costs next to nothing. When the phone is turned its pictures get another size, and
//! a new file begins: few players can follow such a change.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::Instant;

use super::mp4::{Headers, Movie, PICTURE_CLOCK, SOUND_CLOCK};
use crate::net::session::{AudioPacket, VideoFrame};

/// Some seconds of pictures and sound: a disk that falls behind this far loses some.
const WAITING: usize = 1_000;

enum Piece {
    /// A picture, and whether one before it is missing.
    Picture(VideoFrame, bool),
    Sound(AudioPacket, Instant),
    End(Instant),
}

pub struct Recorder {
    pieces: SyncSender<Piece>,
    /// The queue had no room for the last picture.
    lost: AtomicBool,
    thread: JoinHandle<()>,
}

/// The files that were written, and what ended the recording before it was stopped.
#[derive(Debug, Default)]
pub struct Recorded {
    pub files: Vec<PathBuf>,
    pub problem: Option<String>,
}

impl Recorder {
    /// Starts with the next key frame. The files are named after `path`, which has no extension.
    pub fn start(path: PathBuf, done: impl FnOnce(Recorded) + Send + 'static) -> std::io::Result<Recorder> {
        let (pieces, queue) = sync_channel(WAITING);
        let thread = std::thread::Builder::new().name("lumen-record".into()).spawn(move || done(record(&path, &queue)))?;
        Ok(Recorder { pieces, lost: AtomicBool::new(false), thread })
    }

    pub fn picture(&self, frame: &VideoFrame) {
        let missing = self.lost.load(Ordering::Relaxed) || !frame.contiguous;
        self.lost.store(self.pieces.try_send(Piece::Picture(frame.clone(), missing)).is_err(), Ordering::Relaxed);
    }

    pub fn sound(&self, packet: &AudioPacket) {
        let _ = self.pieces.try_send(Piece::Sound(packet.clone(), Instant::now()));
    }

    /// Ends the recording; `done` hears of it. With `wait`, only once the files are whole.
    pub fn stop(self, wait: bool) {
        let Recorder { pieces, thread, .. } = self;
        let _ = pieces.try_send(Piece::End(Instant::now()));
        drop(pieces);
        if wait {
            let _ = thread.join();
        }
    }
}

/// How long after the phone's clock the pieces of one kind arrive, at the least. The fastest ones tell best when they were
/// made, and that puts the pictures and the sound, which have clocks of their own, beside each other.
#[derive(Default)]
struct Lag(Option<i64>);

impl Lag {
    fn see(&mut self, arrived_us: i64, made_us: i64) {
        let lag = arrived_us - made_us;
        self.0 = Some(self.0.map_or(lag, |least| least.min(lag)));
    }
}

/// Hundreds of nanoseconds on a clock with this many ticks per second.
fn clock(time_100ns: i64, ticks: i64) -> i64 {
    (time_100ns * (ticks / 1_000) + 5_000).div_euclid(10_000)
}

fn record(path: &Path, queue: &Receiver<Piece>) -> Recorded {
    let start = Instant::now();
    let since = |at: Instant| at.saturating_duration_since(start).as_micros() as i64;
    let mut done: Vec<PathBuf> = Vec::new();
    let mut movie: Option<(Movie, PathBuf)> = None;
    let (mut pictures, mut sound) = (Lag::default(), Lag::default());
    let mut problem = None;
    // Set after a lost picture: what follows it is broken until a key frame.
    let mut waiting = true;
    let mut end = start;
    while let Ok(piece) = queue.recv() {
        let result = match piece {
            Piece::End(at) => {
                end = at;
                break;
            }
            Piece::Picture(frame, missing) => {
                end = frame.arrived;
                pictures.see(since(frame.arrived), frame.time_100ns / 10);
                waiting = (waiting || missing) && !frame.keyframe;
                if waiting {
                    continue;
                }
                let time = clock(frame.time_100ns, PICTURE_CLOCK);
                let headers = Headers::find(&frame.data).filter(|_| frame.keyframe);
                let same = match (&movie, &headers) {
                    (Some((movie, _)), Some(headers)) => movie.headers() == headers,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                let begun = if same {
                    Ok(())
                } else if let Some(headers) = headers {
                    if let Some(movie) = movie.take() {
                        close(movie, time, &pictures, &sound, &mut done, &mut problem);
                    }
                    let file = part(path, done.len());
                    Movie::create(&file, headers).map(|new| movie = Some((new, file)))
                } else {
                    // Nothing to begin a file with yet.
                    waiting = true;
                    continue;
                };
                begun.and_then(|()| movie.as_mut().map_or(Ok(()), |(movie, _)| movie.picture(&frame.data, time, frame.keyframe)))
            }
            Piece::Sound(packet, arrived) => {
                sound.see(since(arrived), packet.time_100ns / 10);
                let time = clock(packet.time_100ns, SOUND_CLOCK);
                movie.as_mut().map_or(Ok(()), |(movie, _)| movie.sound(&packet.data, time))
            }
        };
        if let Err(error) = result {
            log::warn!("A recording ended: {error}");
            problem = Some(error.to_string());
            break;
        }
    }
    if let Some(movie) = movie {
        let made = since(end) - pictures.0.unwrap_or_default();
        close(movie, made * PICTURE_CLOCK / 1_000_000, &pictures, &sound, &mut done, &mut problem);
    }
    if done.is_empty() && problem.is_none() {
        problem = Some("the phone sent no picture".into());
    }
    Recorded { files: done, problem }
}

/// The file being written. It gets its own name once it is whole.
fn part(path: &Path, index: usize) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(" ({}).mp4.part", index + 1));
    path.with_file_name(name)
}

fn close((movie, file): (Movie, PathBuf), end: i64, pictures: &Lag, sound: &Lag, done: &mut Vec<PathBuf>, problem: &mut Option<String>) {
    let ms = |time: Option<i64>, clock: i64, lag: &Lag| Some((time? * 1_000_000 / clock + lag.0?) / 1_000);
    let (first_picture, first_sound) = movie.starts();
    let after = match (ms(first_picture, PICTURE_CLOCK, pictures), ms(first_sound, SOUND_CLOCK, sound)) {
        (Some(picture), Some(sound)) => sound - picture,
        _ => 0,
    };
    let whole = movie.finish(end, after).and_then(|()| {
        // "Phone 2026-01-31 10.20.30.mp4", then "… (2).mp4" for what came after the phone was turned.
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let name = name.trim_end_matches(".part").replace(" (1).mp4", ".mp4");
        let to = file.with_file_name(name);
        std::fs::rename(&file, &to).map(|()| to)
    });
    match whole {
        Ok(path) => done.push(path),
        Err(error) => {
            log::warn!("A recording could not be finished: {error}");
            let _ = std::fs::remove_file(&file);
            *problem = Some(error.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::sync::Arc;
    use std::time::Duration;

    /// 64 x 48 and 48 x 64, from x264.
    #[rustfmt::skip]
    const WIDE: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x04, 0x7b, 0x01, 0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0xc0, 0xf1, 0x22, 0x64, 0x80, 0, 0, 0, 1, 0x68, 0xce, 0x0f, 0xc8];
    #[rustfmt::skip]
    const TALL: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x0c, 0x9b, 0x01, 0x10, 0x00, 0x00, 0x03, 0x00, 0x10, 0x00, 0x00, 0x03, 0x03, 0xc0, 0xf1, 0x22, 0x64, 0x80, 0, 0, 0, 1, 0x68, 0xce, 0x0f, 0xc8];

    fn frame(headers: Option<&[u8]>, number: i64, contiguous: bool) -> VideoFrame {
        let slice = if headers.is_some() { 0x65 } else { 0x41 };
        let data = [headers.unwrap_or_default(), &[0, 0, 0, 1, slice, 0x88, number as u8 + 1]].concat();
        let keyframe = headers.is_some();
        VideoFrame { data: data.into(), time_100ns: 7_000_000_000 + number * 333_333, keyframe, contiguous, arrived: Instant::now() }
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("lumen-recorder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn recorded(name: &str, frames: impl IntoIterator<Item = VideoFrame>) -> (Recorded, PathBuf) {
        let folder = folder(name);
        let (sender, done) = channel();
        let recorder = Recorder::start(folder.join("Phone"), move |result| sender.send(result).unwrap()).unwrap();
        for frame in frames {
            recorder.picture(&frame);
            recorder.sound(&AudioPacket { data: Arc::new([0xfc, 1, 2]), time_100ns: frame.time_100ns });
        }
        recorder.stop(true);
        (done.recv_timeout(Duration::from_secs(5)).unwrap(), folder)
    }

    #[test]
    fn starts_at_a_key_frame_and_goes_on_after_a_loss_at_the_next() {
        let frames = [
            frame(None, 0, true),
            frame(Some(WIDE), 1, true),
            frame(None, 2, true),
            frame(None, 3, false),
            frame(None, 4, true),
            frame(Some(WIDE), 5, true),
        ];
        let (result, folder) = recorded("loss", frames);
        assert_eq!(result.problem, None);
        let files = result.files;
        assert_eq!(files, [folder.join("Phone.mp4")]);
        let file = std::fs::read(&files[0]).unwrap();
        // The pictures 1, 2 and 5 are in it, and no other.
        let slice = |kind: u8, number: u8| file.windows(7).any(|bytes| bytes == [0, 0, 0, 3, kind, 0x88, number + 1]);
        assert_eq!([slice(0x41, 0), slice(0x65, 1), slice(0x41, 2), slice(0x41, 3), slice(0x41, 4), slice(0x65, 5)], [false, true, true, false, false, true]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_turned_phone_begins_another_file() {
        let (result, folder) = recorded("turned", [frame(Some(WIDE), 0, true), frame(None, 1, true), frame(Some(TALL), 2, true), frame(None, 3, true)]);
        assert_eq!(result.files, [folder.join("Phone.mp4"), folder.join("Phone (2).mp4")]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn nothing_to_record_leaves_no_file() {
        let (result, folder) = recorded("nothing", [frame(None, 0, true)]);
        assert!(result.files.is_empty() && result.problem.is_some());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Records a real H.264 file with delimiters between its pictures, at 30 a second, with a tone that is silent for a
    /// while: `LUMEN_H264=in.h264 LUMEN_MP4=/folder/name cargo test -p lumen-desktop -- --ignored a_real_stream`.
    #[test]
    #[ignore = "needs a video, and something to look at the result with"]
    fn a_real_stream() {
        let data = std::fs::read(std::env::var("LUMEN_H264").unwrap()).unwrap();
        let mut starts: Vec<usize> = data.windows(5).enumerate().filter(|(_, bytes)| bytes[..4] == [0, 0, 0, 1] && bytes[4] & 0x1f == 9).map(|(at, _)| at).collect();
        starts.push(data.len());
        let recorder = Recorder::start(std::env::var("LUMEN_MP4").unwrap().into(), |result| println!("{result:?}")).unwrap();
        let mut encoder = lumen_kit::sound::Encoder::new(lumen_kit::sound::Layout::Stereo, 128_000).unwrap();
        let mut packets = 0i64;
        for (index, range) in starts.windows(2).enumerate() {
            let unit = &data[range[0]..range[1]];
            let made = index as i64 * 10_000_000 / 30;
            // Its clock starts somewhere else than the sound's.
            let keyframe = Headers::find(unit).is_some();
            recorder.picture(&VideoFrame { data: unit.into(), time_100ns: 123_456_789 + made, keyframe, contiguous: true, arrived: Instant::now() });
            while packets * 200_000 <= made {
                // A second of tone, a second of nothing, and so on.
                let samples: Vec<i16> = (0..1_920).map(|sample| (((packets * 960 + sample / 2) as f32 * 0.0576).sin() * 9_000.0) as i16).collect();
                let packet = encoder.encode(&samples).unwrap().to_vec();
                if packets / 50 % 2 == 0 {
                    recorder.sound(&AudioPacket { data: packet.into(), time_100ns: 9_876_543_210 + packets * 200_000 });
                }
                packets += 1;
            }
            std::thread::sleep(Duration::from_millis(33));
        }
        recorder.stop(true);
    }
}
