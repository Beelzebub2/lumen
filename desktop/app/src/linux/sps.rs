//! Tells the decoder that pictures come in the order they are shown. A phone's encoder never reorders them, but few say
//! so in their stream's header (the sequence parameter set), and then GStreamer's decoders on graphics cards wait for
//! more pictures before they give one out.

/// The same H.264 (with start codes), with every header in it saying that pictures are not reordered and that the
/// decoder has room for one more than it needs. Without that room a finished picture waits for the next one.
pub fn in_order(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut from = 0;
    while let Some(start) = start_code(data, from) {
        let end = start_code(data, start).map_or(data.len(), |next| next - 3);
        // A longer start code's zeros belong to it, not to the unit before it.
        let unit = &data[start..end];
        let unit = &unit[..unit.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1)];
        match unit.first().filter(|kind| *kind & 0x1F == 7).and_then(|_| rewritten(&unit[1..])) {
            Some(header) => {
                out.extend_from_slice(&data[from..=start]);
                out.extend(header);
                from = start + unit.len();
            }
            None => {
                out.extend_from_slice(&data[from..end]);
                from = end;
            }
        }
    }
    out.extend_from_slice(&data[from..]);
    out
}

/// Where the first unit after `from` begins, just behind its start code.
fn start_code(data: &[u8], from: usize) -> Option<usize> {
    data[from..].windows(3).position(|bytes| bytes == [0, 0, 1]).map(|at| from + at + 3)
}

/// A header's bytes with its last part written anew, or `None` when it makes no sense.
fn rewritten(header: &[u8]) -> Option<Vec<u8>> {
    let mut bits = Bits { bytes: without_guards(header), at: 0 };
    let references = bits.up_to_references()?;
    bits.up_to_usability()?;
    let mut out = Writer::default();
    if bits.peek()? {
        // Keep what the encoder says about colours and timing.
        bits.skip(1)?;
        bits.up_to_restriction()?;
        out.copy(&bits);
    } else {
        out.copy(&bits);
        out.write(1, 1);
        out.write(0, 8);
    }
    out.write(1, 1);
    out.write(1, 1);
    // The usual limits, then: nothing reordered, and room for one picture more than is referred to.
    for value in [2, 1, 16, 16, 0, (references + 1).min(16)] {
        out.number(value);
    }
    out.write(1, 1);
    Some(with_guards(&out.bytes))
}

/// Inside a unit, a 3 is put in wherever the bytes would look like a start code.
fn without_guards(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for byte in data {
        if zeros >= 2 && *byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        out.push(*byte);
    }
    out
}

fn with_guards(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(data.len() + 4);
    let mut zeros = 0;
    for byte in data {
        if zeros >= 2 && *byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if *byte == 0 { zeros + 1 } else { 0 };
        out.push(*byte);
    }
    out
}

/// Reads the header bit by bit, in the order of the H.264 standard (7.3.2.1.1 and E.1.1).
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn peek(&self) -> Option<bool> {
        self.bytes.get(self.at / 8).map(|byte| byte >> (7 - self.at % 8) & 1 == 1)
    }

    fn flag(&mut self) -> Option<bool> {
        let flag = self.peek()?;
        self.at += 1;
        Some(flag)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.at += count;
        (self.at <= self.bytes.len() * 8).then_some(())
    }

    fn read(&mut self, count: usize) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some(value << 1 | u32::from(self.flag()?)))
    }

    /// A number written with as many zeros in front as it has bits behind its first.
    fn number(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.read(zeros)?)
    }

    fn signed(&mut self) -> Option<i64> {
        let value = i64::from(self.number()?);
        Some(if value % 2 == 1 { (value + 1) / 2 } else { -value / 2 })
    }

    fn numbers(&mut self, count: u32) -> Option<()> {
        (0..count).try_for_each(|_| self.number().map(drop))
    }

    /// From the start to how many pictures are referred to, which it returns.
    fn up_to_references(&mut self) -> Option<u32> {
        let profile = self.read(8)?;
        self.skip(16)?;
        self.number()?;
        if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
            let colours = self.number()?;
            if colours == 3 {
                self.skip(1)?;
            }
            self.numbers(2)?;
            self.skip(1)?;
            if self.flag()? {
                for list in 0..if colours == 3 { 12 } else { 8 } {
                    if self.flag()? {
                        self.scaling_list(if list < 6 { 16 } else { 64 })?;
                    }
                }
            }
        }
        self.number()?;
        match self.number()? {
            0 => self.numbers(1)?,
            1 => {
                self.skip(1)?;
                self.numbers(2)?;
                let cycle = self.number().filter(|cycle| *cycle < 256)?;
                self.numbers(cycle)?;
            }
            _ => {}
        }
        self.number()
    }

    fn scaling_list(&mut self, size: u32) -> Option<()> {
        let (mut last, mut next) = (8, 8);
        for _ in 0..size {
            if next != 0 {
                next = (last + self.signed()?).rem_euclid(256);
            }
            last = if next == 0 { last } else { next };
        }
        Some(())
    }

    /// On to the flag that says whether anything about colours, timing and order follows.
    fn up_to_usability(&mut self) -> Option<()> {
        self.skip(1)?;
        self.numbers(2)?;
        if !self.flag()? {
            self.skip(1)?;
        }
        self.skip(1)?;
        if self.flag()? {
            self.numbers(4)?;
        }
        Some(())
    }

    /// On to the flag that says whether anything about the order follows.
    fn up_to_restriction(&mut self) -> Option<()> {
        // The shape of a pixel, overscan, colours, where colours are measured, and timing.
        if self.flag()? && self.read(8)? == 255 {
            self.skip(32)?;
        }
        if self.flag()? {
            self.skip(1)?;
        }
        if self.flag()? {
            self.skip(4)?;
            if self.flag()? {
                self.skip(24)?;
            }
        }
        if self.flag()? {
            self.numbers(2)?;
        }
        if self.flag()? {
            self.skip(65)?;
        }
        let mut buffered = false;
        for _ in 0..2 {
            if self.flag()? {
                buffered = true;
                let count = self.number().filter(|count| *count < 32)? + 1;
                self.skip(8)?;
                for _ in 0..count {
                    self.numbers(2)?;
                    self.skip(1)?;
                }
                self.skip(20)?;
            }
        }
        self.skip(if buffered { 2 } else { 1 })
    }
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
    used: usize,
}

impl Writer {
    fn write(&mut self, value: u32, count: usize) {
        for bit in (0..count).rev() {
            if self.used % 8 == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= ((value >> bit & 1) as u8) << (7 - self.used % 8);
            self.used += 1;
        }
    }

    fn number(&mut self, value: u32) {
        let digits = (value + 1).ilog2() as usize;
        self.write(0, digits);
        self.write(value + 1, digits + 1);
    }

    /// Everything that was read so far.
    fn copy(&mut self, bits: &Bits) {
        let mut from = Bits { bytes: bits.bytes.clone(), at: 0 };
        for _ in 0..bits.at {
            self.write(u32::from(from.flag().unwrap_or_default()), 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a header says at its end: how many pictures are reordered, and how many the decoder has room for.
    fn order(header: &[u8]) -> Option<(u32, u32, u32)> {
        let mut bits = Bits { bytes: without_guards(&header[1..]), at: 0 };
        let references = bits.up_to_references()?;
        bits.up_to_usability()?;
        if !bits.flag()? {
            return None;
        }
        bits.up_to_restriction()?;
        if !bits.flag()? {
            return None;
        }
        bits.skip(1)?;
        bits.numbers(4)?;
        Some((references, bits.number()?, bits.number()?))
    }

    /// 1080x2340 in High profile from x264, which says in its last bytes that pictures are not reordered.
    const HIGH: [u8; 31] = [
        0x67, 0x64, 0x00, 0x33, 0xAC, 0xB4, 0x02, 0x20, 0x09, 0x3F, 0x2C, 0xF8, 0x0B, 0x50, 0x10, 0x10, 0x14, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00,
        0x03, 0x01, 0xE2, 0x3C, 0x60, 0xCA, 0x80,
    ];
    /// 640x480 in Constrained Baseline, without anything after the size.
    const BASELINE: [u8; 9] = [0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x02, 0x80, 0xF6, 0x40];

    #[test]
    fn a_header_that_says_nothing_about_order_gets_it() {
        assert_eq!(order(&BASELINE), None);
        let mut stream = vec![0, 0, 0, 1, 9, 0xF0, 0, 0, 0, 1];
        stream.extend(BASELINE);
        let rest = [0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x33];
        stream.extend(rest);
        let changed = in_order(&stream);
        // Everything around the header stays as it was.
        assert_eq!(changed[..14], stream[..14]);
        assert!(changed.ends_with(&rest));
        let header = &changed[10..changed.len() - rest.len()];
        let (references, reordered, room) = order(header).unwrap();
        assert_eq!((reordered, room), (0, references + 1));
        // Once is enough.
        assert_eq!(in_order(&changed), changed);
    }

    #[test]
    fn a_header_that_leaves_no_room_gets_some() {
        assert_eq!(order(&HIGH), Some((1, 0, 1)));
        let changed = in_order(&[&[0, 0, 0, 1], &HIGH[..], &[0, 0, 1, 0x68, 0xEF]].concat());
        assert_eq!(order(&changed[4..changed.len() - 5]), Some((1, 0, 2)));
    }

    #[test]
    fn nonsense_and_other_units_pass_untouched() {
        for data in [&[][..], &[0, 0, 1], &[0, 0, 1, 0x67], &[0, 0, 0, 1, 0x67, 0x64, 0, 0x1F], &[0, 0, 1, 0x61, 1, 2, 0, 0, 1, 0x61, 3, 0], &[1, 2, 3], &HIGH[..7]] {
            assert_eq!(in_order(data), data);
        }
    }

    #[test]
    fn numbers_and_guards_survive_the_round_trip() {
        let mut writer = Writer::default();
        let values = [0, 1, 2, 3, 7, 8, 254, 255, 65_535];
        values.iter().for_each(|value| writer.number(*value));
        let mut bits = Bits { bytes: writer.bytes, at: 0 };
        for value in values {
            assert_eq!(bits.number(), Some(value));
        }
        for plain in [&[0, 0, 0, 0, 0][..], &[1, 0, 0, 1, 0, 0, 2], &[0, 0, 3, 0, 0, 4]] {
            let guarded = with_guards(plain);
            assert!(!guarded.windows(3).any(|bytes| bytes[..2] == [0, 0] && bytes[2] < 3));
            assert_eq!(without_guards(&guarded), plain);
        }
    }
}
