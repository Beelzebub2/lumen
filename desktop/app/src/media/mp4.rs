//! Writes MP4 files: one H.264 picture track and one Opus sound track, copied in as they came. The pictures and sound go
//! straight to disk; the lists that say where each one is follow when the file is finished.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;

/// The pictures' clock, as in RTP.
pub const PICTURE_CLOCK: i64 = 90_000;
/// The sound's clock: Opus always counts in 48 kHz.
pub const SOUND_CLOCK: i64 = 48_000;
/// The clock of the whole film, for where tracks start.
const FILM_CLOCK: i64 = 1_000;

/// 20 ms of stereo silence in Opus.
const SILENCE: [u8; 3] = [0xfc, 0xff, 0xfe];
const SILENCE_LENGTH: i64 = SOUND_CLOCK / 50;

/// The parts of an Annex B stream (start codes between them), without the start codes.
pub fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= data.len() {
        if data[at..at + 3] == [0, 0, 1] {
            starts.push(at);
            at += 3;
        } else {
            at += 1;
        }
    }
    (0..starts.len()).map(move |index| {
        let end = starts.get(index + 1).copied().unwrap_or(data.len());
        let mut unit = &data[starts[index] + 3..end];
        // The zeros before the next start code belong to it, not to this unit.
        while let [rest @ .., 0] = unit {
            unit = rest;
        }
        unit
    })
}

const SPS: u8 = 7;
const PPS: u8 = 8;
const DELIMITER: u8 = 9;

fn kind(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |first| first & 0x1f)
}

/// What a decoder needs before the first picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Headers {
    sps: Vec<u8>,
    pps: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Headers {
    /// The headers in a key frame, when it carries them.
    pub fn find(data: &[u8]) -> Option<Headers> {
        let sps = units(data).find(|unit| kind(unit) == SPS && unit.len() >= 4)?;
        let pps = units(data).find(|unit| kind(unit) == PPS)?;
        let (width, height) = picture_size(sps)?;
        Some(Headers { sps: sps.to_vec(), pps: pps.to_vec(), width, height })
    }
}

/// Reads bits, the way H.264 packs them.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.bytes.get(self.at / 8)?;
        let bit = byte >> (7 - self.at % 8) & 1;
        self.at += 1;
        Some(bit.into())
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some(value << 1 | self.bit()?))
    }

    /// An Exp-Golomb number.
    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }

    fn signed(&mut self) -> Option<i32> {
        let value = self.number()? as i64;
        Some(if value % 2 == 0 { -(value / 2) } else { value / 2 + 1 } as i32)
    }
}

/// The visible size in a sequence parameter set.
fn picture_size(sps: &[u8]) -> Option<(u32, u32)> {
    // A 3 after two zeros is there only so that no start code shows up inside.
    let mut bytes = Vec::with_capacity(sps.len());
    let mut zeros = 0;
    for &byte in &sps[1..] {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        bytes.push(byte);
    }
    let mut bits = Bits { bytes, at: 0 };
    let profile = bits.bits(8)?;
    bits.bits(16)?;
    bits.number()?;
    let mut chroma = 1;
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128) {
        chroma = bits.number()?;
        if chroma == 3 {
            bits.bit()?;
        }
        bits.number()?;
        bits.number()?;
        bits.bit()?;
        if bits.bit()? == 1 {
            for list in 0..if chroma == 3 { 12 } else { 8 } {
                if bits.bit()? == 1 {
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..if list < 6 { 16 } else { 64 } {
                        if next != 0 {
                            next = (last + bits.signed()? + 256) % 256;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }
    bits.number()?;
    match bits.number()? {
        0 => drop(bits.number()?),
        1 => {
            bits.bit()?;
            bits.signed()?;
            bits.signed()?;
            for _ in 0..bits.number()?.min(255) {
                bits.signed()?;
            }
        }
        _ => {}
    }
    bits.number()?;
    bits.bit()?;
    let across = bits.number()?.checked_add(1)?.checked_mul(16)?;
    let down = bits.number()?.checked_add(1)?.checked_mul(16)?;
    let frames = bits.bit()?;
    if frames == 0 {
        bits.bit()?;
    }
    bits.bit()?;
    let height = down.checked_mul(2 - frames)?;
    let (mut right, mut bottom) = (0, 0);
    if bits.bit()? == 1 {
        let (x, y) = match chroma {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        let sides = [bits.number()?, bits.number()?, bits.number()?, bits.number()?];
        right = sides[0].checked_add(sides[1])?.checked_mul(x)?;
        bottom = sides[2].checked_add(sides[3])?.checked_mul(y * (2 - frames))?;
    }
    let size = (across.checked_sub(right)?, height.checked_sub(bottom)?);
    (size.0 > 0 && size.1 > 0 && size.0 <= 16_384 && size.1 <= 16_384).then_some(size)
}

/// How long an Opus packet plays, on the sound's clock (RFC 6716, 3.1).
fn packet_length(packet: &[u8]) -> Option<i64> {
    let first = *packet.first()?;
    let frame = match first >> 3 {
        config @ 0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
        config @ 12..=15 => [480, 960][usize::from(config % 2)],
        config => [120, 240, 480, 960][usize::from(config % 4)],
    };
    let frames = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => i64::from(*packet.get(1)? & 0x3f),
    };
    Some(frame * frames).filter(|length| (1..=5760).contains(length))
}

/// What the lists at the end say of one track.
#[derive(Default)]
struct Track {
    sizes: Vec<u32>,
    places: Vec<u64>,
    /// How long each sample is shown or heard, on the track's clock.
    lengths: Vec<u32>,
    /// The samples a player can start from, counted from 1. Only pictures have others.
    keys: Vec<u32>,
    /// When the first one is, and when the latest one is.
    first: Option<i64>,
    last: i64,
}

impl Track {
    fn length(&self) -> u64 {
        self.lengths.iter().map(|length| u64::from(*length)).sum()
    }
}

pub struct Movie {
    file: File,
    headers: Headers,
    /// How much of the file is good: a sample that did not fit on the disk is not in it.
    written: u64,
    pictures: Track,
    sound: Track,
    buffer: Vec<u8>,
}

const FILE_KIND: [u8; 24] = *b"\0\0\0\x18ftypisom\0\0\x02\0isomavc1";
/// The box around the pictures and sound: its size goes in the last eight bytes at the end.
const CONTENTS: [u8; 16] = *b"\0\0\0\x01mdat\0\0\0\0\0\0\0\0";
const CONTENTS_AT: u64 = FILE_KIND.len() as u64;

impl Movie {
    pub fn create(path: &Path, headers: Headers) -> io::Result<Movie> {
        let mut file = File::create(path)?;
        file.write_all(&FILE_KIND)?;
        file.write_all(&CONTENTS)?;
        let written = CONTENTS_AT + CONTENTS.len() as u64;
        Ok(Movie { file, headers, written, pictures: Track::default(), sound: Track::default(), buffer: Vec::new() })
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Adds one encoded picture (Annex B) at `time` on the pictures' clock. The first has to be a key frame.
    pub fn picture(&mut self, data: &[u8], time: i64, key: bool) -> io::Result<()> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.clear();
        for unit in units(data).filter(|unit| !unit.is_empty() && !matches!(kind(unit), SPS | PPS | DELIMITER)) {
            buffer.extend_from_slice(&(unit.len() as u32).to_be_bytes());
            buffer.extend_from_slice(unit);
        }
        let result = if buffer.is_empty() {
            Ok(())
        } else {
            let time = if self.pictures.first.is_some() { time.max(self.pictures.last + 1) } else { time };
            append(&mut self.file, &mut self.written, &mut self.pictures, &buffer).map(|()| {
                begin(&mut self.pictures, time);
                if key {
                    self.pictures.keys.push(self.pictures.sizes.len() as u32);
                }
            })
        };
        self.buffer = buffer;
        result
    }

    /// Adds one Opus packet at `time` on the sound's clock. The phone sends nothing while it is silent; silence goes in.
    pub fn sound(&mut self, packet: &[u8], time: i64) -> io::Result<()> {
        let Some(length) = packet_length(packet) else { return Ok(()) };
        if self.sound.first.is_some() {
            let mut gap = time - self.sound.last;
            if (-SOUND_CLOCK..=-length).contains(&gap) {
                // Heard already.
                return Ok(());
            }
            while gap >= SILENCE_LENGTH {
                append(&mut self.file, &mut self.written, &mut self.sound, &SILENCE)?;
                self.sound.lengths.push(SILENCE_LENGTH as u32);
                self.sound.last += SILENCE_LENGTH;
                gap -= SILENCE_LENGTH;
            }
            if gap > 0 {
                *self.sound.lengths.last_mut().expect("there is a first one") += gap as u32;
                self.sound.last += gap;
            }
        }
        append(&mut self.file, &mut self.written, &mut self.sound, packet)?;
        self.sound.first.get_or_insert(time);
        self.sound.lengths.push(length as u32);
        self.sound.last = if self.sound.lengths.len() == 1 { time } else { self.sound.last } + length;
        Ok(())
    }

    /// When the first picture and the first sound are, each on its own clock.
    pub fn starts(&self) -> (Option<i64>, Option<i64>) {
        (self.pictures.first, self.sound.first)
    }

    /// Writes the lists. The last picture stays until `end` on the pictures' clock, and the sound starts `sound_after`
    /// milliseconds after the first picture; before it, when that is negative.
    pub fn finish(mut self, end: i64, sound_after: i64) -> io::Result<()> {
        if self.pictures.sizes.is_empty() {
            return Err(io::Error::other("there was no picture"));
        }
        let last = (end - self.pictures.last).clamp(PICTURE_CLOCK / 120, i64::from(u32::MAX));
        self.pictures.lengths.push(last as u32);
        // What a full disk cut short.
        self.file.set_len(self.written)?;
        self.file.seek(SeekFrom::Start(self.written))?;
        let lists = self.lists(sound_after);
        self.file.write_all(&lists)?;
        self.file.seek(SeekFrom::Start(CONTENTS_AT + 8))?;
        self.file.write_all(&(self.written - CONTENTS_AT).to_be_bytes())?;
        self.file.sync_all()
    }

    fn lists(&self, sound_after: i64) -> Vec<u8> {
        let film = |length: u64, clock: i64| length * FILM_CLOCK as u64 / clock as u64;
        let picture_length = film(self.pictures.length(), PICTURE_CLOCK);
        let has_sound = !self.sound.sizes.is_empty();
        let skipped = (-sound_after).max(0) as u64;
        let sound_length = film(self.sound.length(), SOUND_CLOCK).saturating_sub(skipped);
        let has_sound = has_sound && sound_length > 0;
        let length = if has_sound { picture_length.max(sound_length + sound_after.max(0) as u64) } else { picture_length };

        boxed(b"moov", |out| {
            out.extend(boxed(b"mvhd", |out| {
                out.extend(version(1, 0));
                out.extend([0; 16]);
                out.extend((FILM_CLOCK as u32).to_be_bytes());
                out.extend(length.to_be_bytes());
                out.extend(0x0001_0000u32.to_be_bytes());
                out.extend(0x0100u16.to_be_bytes());
                out.extend([0; 10]);
                out.extend(upright());
                out.extend([0; 24]);
                out.extend(3u32.to_be_bytes());
            }));
            out.extend(self.track(1, &self.pictures, PICTURE_CLOCK, picture_length, &[(picture_length, 0)]));
            if has_sound {
                let mut edits = Vec::new();
                if sound_after > 0 {
                    // Nothing plays for a while.
                    edits.push((sound_after as u64, -1));
                }
                edits.push((sound_length, skipped as i64 * SOUND_CLOCK / FILM_CLOCK));
                let whole = sound_length + sound_after.max(0) as u64;
                out.extend(self.track(2, &self.sound, SOUND_CLOCK, whole, &edits));
            }
        })
    }

    /// `edits` say what of the track plays when: how long, on the film's clock, and from where, on the track's.
    fn track(&self, number: u32, track: &Track, clock: i64, length: u64, edits: &[(u64, i64)]) -> Vec<u8> {
        let pictures = number == 1;
        let (width, height) = if pictures { (self.headers.width, self.headers.height) } else { (0, 0) };
        boxed(b"trak", |out| {
            out.extend(boxed(b"tkhd", |out| {
                out.extend(version(1, 3));
                out.extend([0; 16]);
                out.extend(number.to_be_bytes());
                out.extend([0; 4]);
                out.extend(length.to_be_bytes());
                out.extend([0; 12]);
                out.extend(if pictures { 0u16 } else { 0x0100 }.to_be_bytes());
                out.extend([0; 2]);
                out.extend(upright());
                out.extend((width << 16).to_be_bytes());
                out.extend((height << 16).to_be_bytes());
            }));
            out.extend(boxed(b"edts", |out| {
                out.extend(boxed(b"elst", |out| {
                    out.extend(version(1, 0));
                    out.extend((edits.len() as u32).to_be_bytes());
                    for (length, from) in edits {
                        out.extend(length.to_be_bytes());
                        out.extend(from.to_be_bytes());
                        out.extend(0x0001_0000u32.to_be_bytes());
                    }
                }))
            }));
            out.extend(boxed(b"mdia", |out| {
                out.extend(boxed(b"mdhd", |out| {
                    out.extend(version(1, 0));
                    out.extend([0; 16]);
                    out.extend((clock as u32).to_be_bytes());
                    out.extend(track.length().to_be_bytes());
                    // No language: "und".
                    out.extend([0x55, 0xc4, 0, 0]);
                }));
                out.extend(boxed(b"hdlr", |out| {
                    out.extend([0; 8]);
                    out.extend(if pictures { b"vide" } else { b"soun" });
                    out.extend([0; 12]);
                    out.extend(b"PhoneDeskSync\0");
                }));
                out.extend(boxed(b"minf", |out| {
                    out.extend(if pictures {
                        boxed(b"vmhd", |out| out.extend([version(0, 1).as_slice(), &[0; 8]].concat()))
                    } else {
                        boxed(b"smhd", |out| out.extend([0; 8]))
                    });
                    out.extend(boxed(b"dinf", |out| {
                        out.extend(boxed(b"dref", |out| {
                            out.extend([0, 0, 0, 0, 0, 0, 0, 1]);
                            // The pictures and sound are in this file.
                            out.extend(boxed(b"url ", |out| out.extend(version(0, 1))));
                        }))
                    }));
                    out.extend(self.table(track, pictures));
                }));
            }));
        })
    }

    fn table(&self, track: &Track, pictures: bool) -> Vec<u8> {
        boxed(b"stbl", |out| {
            out.extend(boxed(b"stsd", |out| {
                out.extend([0, 0, 0, 0, 0, 0, 0, 1]);
                out.extend(if pictures { self.picture_kind() } else { sound_kind() });
            }));
            // Lengths that repeat are told once.
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for &length in &track.lengths {
                match runs.last_mut() {
                    Some((count, same)) if *same == length => *count += 1,
                    _ => runs.push((1, length)),
                }
            }
            out.extend(boxed(b"stts", |out| {
                out.extend([0; 4]);
                out.extend((runs.len() as u32).to_be_bytes());
                for (count, length) in runs {
                    out.extend(count.to_be_bytes());
                    out.extend(length.to_be_bytes());
                }
            }));
            if pictures {
                out.extend(boxed(b"stss", |out| {
                    out.extend([0; 4]);
                    out.extend((track.keys.len() as u32).to_be_bytes());
                    track.keys.iter().for_each(|key| out.extend(key.to_be_bytes()));
                }));
            }
            out.extend(boxed(b"stsc", |out| {
                // Each sample is a chunk of its own.
                [0u32, 1, 1, 1, 1].iter().for_each(|number| out.extend(number.to_be_bytes()));
            }));
            out.extend(boxed(b"stsz", |out| {
                out.extend([0; 8]);
                out.extend((track.sizes.len() as u32).to_be_bytes());
                track.sizes.iter().for_each(|size| out.extend(size.to_be_bytes()));
            }));
            out.extend(boxed(b"co64", |out| {
                out.extend([0; 4]);
                out.extend((track.places.len() as u32).to_be_bytes());
                track.places.iter().for_each(|place| out.extend(place.to_be_bytes()));
            }));
        })
    }

    fn picture_kind(&self) -> Vec<u8> {
        let Headers { sps, pps, width, height } = &self.headers;
        boxed(b"avc1", |out| {
            out.extend([0, 0, 0, 0, 0, 0, 0, 1]);
            out.extend([0; 16]);
            out.extend((*width as u16).to_be_bytes());
            out.extend((*height as u16).to_be_bytes());
            // 72 points per inch, one picture in each sample, no name.
            out.extend(0x0048_0000u32.to_be_bytes());
            out.extend(0x0048_0000u32.to_be_bytes());
            out.extend([0; 4]);
            out.extend(1u16.to_be_bytes());
            out.extend([0; 32]);
            out.extend([0, 0x18, 0xff, 0xff]);
            out.extend(boxed(b"avcC", |out| {
                // Lengths of four bytes before each unit, and one of each header.
                out.extend([1, sps[1], sps[2], sps[3], 0xff, 0xe1]);
                out.extend((sps.len() as u16).to_be_bytes());
                out.extend(sps);
                out.push(1);
                out.extend((pps.len() as u16).to_be_bytes());
                out.extend(pps);
                if matches!(sps[1], 100 | 110 | 122 | 144) {
                    // 4:2:0 with 8 bits, as every phone's encoder makes it.
                    out.extend([0xfd, 0xf8, 0xf8, 0]);
                }
            }));
        })
    }
}

fn sound_kind() -> Vec<u8> {
    boxed(b"Opus", |out| {
        out.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        out.extend([0; 8]);
        out.extend([0, 2, 0, 16, 0, 0, 0, 0]);
        out.extend(((SOUND_CLOCK as u32) << 16).to_be_bytes());
        out.extend(boxed(b"dOps", |out| {
            out.extend([0, 2, 0, 0]);
            out.extend((SOUND_CLOCK as u32).to_be_bytes());
            out.extend([0, 0, 0]);
        }));
    })
}

/// Puts a sample at the end of the file. One that does not fit leaves the file as it was.
fn append(file: &mut File, written: &mut u64, track: &mut Track, sample: &[u8]) -> io::Result<()> {
    if let Err(error) = file.write_all(sample) {
        let _ = file.seek(SeekFrom::Start(*written));
        return Err(error);
    }
    track.places.push(*written);
    track.sizes.push(sample.len() as u32);
    *written += sample.len() as u64;
    Ok(())
}

/// The picture before is shown until this one.
fn begin(track: &mut Track, time: i64) {
    if track.first.is_some() {
        track.lengths.push((time - track.last).clamp(1, i64::from(u32::MAX)) as u32);
    }
    track.first.get_or_insert(time);
    track.last = time;
}

fn boxed(name: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = vec![0; 4];
    out.extend(name);
    fill(&mut out);
    let size = out.len() as u32;
    out[..4].copy_from_slice(&size.to_be_bytes());
    out
}

fn version(version: u8, flags: u32) -> [u8; 4] {
    (u32::from(version) << 24 | flags).to_be_bytes()
}

/// The matrix that turns nothing.
fn upright() -> Vec<u8> {
    [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000].iter().flat_map(|number| number.to_be_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sps(size: &str) -> Vec<u8> {
        (0..size.len()).step_by(2).map(|at| u8::from_str_radix(&size[at..at + 2], 16).unwrap()).collect()
    }

    const SIZES: [(&str, (u32, u32)); 7] = [
        ("6742c00ad9047b0110000003001000000303c0f1226480", (64, 48)),
        ("6742c00ad90c9b0110000003001000000303c0f1226480", (48, 64)),
        ("674d4032eca0220096f2f80880000003008000001e078c18cb", (1080, 2400)),
        ("67640032acd940440127e59f0110000003001000000303c0f1831960", (1080, 2340)),
        ("67640020acd940b40bffbc0440000003004000000f03c60c6580", (720, 1516)),
        ("67640032acd940258089f970110000030001000003003c0f183196", (2400, 1080)),
        ("6764001facd940d83de6f0110000030001000003003c0f183196", (854, 480)),
    ];

    #[test]
    fn splits_a_stream_at_its_start_codes() {
        let data = [0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x65, 0, 0, 3, 1];
        assert_eq!(units(&data).collect::<Vec<_>>(), [&[9, 0xf0][..], &[0x67, 1, 2], &[0x65, 0, 0, 3, 1]]);
        assert_eq!(units(&[1, 2, 3]).count(), 0);
    }

    #[test]
    fn reads_the_size_in_the_headers() {
        // Written by x264: baseline, main and high profiles, and sizes that are not whole blocks.
        for (header, size) in SIZES {
            assert_eq!(picture_size(&sps(header)), Some(size), "{header}");
        }
        assert_eq!(picture_size(&[0x67, 0x42]), None);
        assert_eq!(picture_size(&[0x67, 0, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn knows_how_long_a_packet_plays() {
        assert_eq!(packet_length(&SILENCE), Some(960));
        // 10 ms, two of 20 ms, and three of 20 ms.
        assert_eq!(packet_length(&[0xf4]), Some(480));
        assert_eq!(packet_length(&[0xfd]), Some(1920));
        assert_eq!(packet_length(&[0xff, 3]), Some(2880));
        assert_eq!(packet_length(&[]), None);
        assert_eq!(packet_length(&[0xff]), None);
    }

    #[test]
    fn silence_fills_what_the_phone_did_not_send() {
        let path = std::env::temp_dir().join(format!("lumen-mp4-{}", std::process::id()));
        let headers = Headers { sps: sps(SIZES[0].0), pps: vec![0x68, 0xce], width: 64, height: 48 };
        let mut movie = Movie::create(&path, headers).unwrap();
        movie.picture(&[0, 0, 0, 1, 0x65, 1], 0, true).unwrap();
        let packet = [0xfc, 1];
        movie.sound(&packet, 1_000).unwrap();
        movie.sound(&packet, 1_960).unwrap();
        // The same again, then 50 ms of nothing.
        movie.sound(&packet, 1_960).unwrap();
        movie.sound(&packet, 2_920 + 2_400).unwrap();
        assert_eq!(movie.sound.lengths, [960, 960, 960, 1_440, 960]);
        assert_eq!(movie.sound.sizes, [2, 2, 3, 3, 2]);
        assert_eq!(movie.sound.last, 2_920 + 2_400 + 960);
        movie.finish(90_000, 0).unwrap();
        let file = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        // Three boxes that fill the file, the middle one with its size in eight bytes.
        assert_eq!(&file[4..8], b"ftyp");
        assert_eq!(&file[28..32], b"mdat");
        let contents = u64::from_be_bytes(file[32..40].try_into().unwrap()) as usize;
        let lists = 24 + contents;
        assert_eq!(&file[lists + 4..lists + 8], b"moov");
        assert_eq!(lists + u32::from_be_bytes(file[lists..lists + 4].try_into().unwrap()) as usize, file.len());
    }
}
