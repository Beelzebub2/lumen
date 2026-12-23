//! Screenshots: the decoded picture as red, green and blue.

use super::video::{needed, Frame};
use super::Gpu;

/// The picture as RGBA pixels, `width` × `height`.
pub fn read(_gpu: &Gpu, frame: &Frame) -> Result<(u32, u32, Vec<u8>), String> {
    let (width, height) = frame.size;
    let (light, light_row) = frame.planes.plane(0);
    let (first, first_row) = frame.planes.plane(1);
    // With both colours in one plane, the second is one byte further on.
    let (second, second_row) = if frame.together { (first.get(1..).unwrap_or_default(), first_row) } else { frame.planes.plane(2) };
    let step = if frame.together { 2 } else { 1 };
    let half = frame.half();
    if light.len() < needed(frame.size, 1, light_row) || first.len() < needed(half, step, first_row) || second.len() + 1 < needed(half, step, second_row) {
        return Err("the picture is incomplete".into());
    }
    let ([low, middle, _], matrix) = frame.color.to_rgb();
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let tint = x / 2 * step as usize;
            let light = f32::from(light[y * light_row + x]) / 255.0 - low;
            let u = f32::from(first[y / 2 * first_row + tint]) / 255.0 - middle;
            let v = f32::from(second[y / 2 * second_row + tint]) / 255.0 - middle;
            for channel in 0..3 {
                let value = light * matrix[channel] + u * matrix[3 + channel] + v * matrix[6 + channel];
                pixels.push((value * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            pixels.push(255);
        }
    }
    Ok((width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::super::video::{Color, Planes};
    use super::*;
    use std::sync::Arc;

    struct Bytes(Vec<Vec<u8>>, Vec<usize>);

    impl Planes for Bytes {
        fn plane(&self, index: usize) -> (&[u8], usize) {
            (&self.0[index], self.1[index])
        }
    }

    /// The first pixel of a picture in one colour, whose rows have room to spare.
    fn pixel([y, u, v]: [u8; 3], together: bool, color: Color) -> [u8; 3] {
        let tint = if together { Bytes(vec![vec![y; 24], [u, v].repeat(8)], vec![8, 8]) } else { Bytes(vec![vec![y; 24], vec![u; 8], vec![v; 8]], vec![8, 4, 4]) };
        let frame = Frame { planes: Arc::new(tint), size: (3, 3), together, color };
        let (width, height, pixels) = read(&Gpu::default(), &frame).unwrap();
        assert_eq!((width, height, pixels.len()), (3, 3, 36));
        [pixels[32], pixels[33], pixels[34]]
    }

    #[test]
    fn colours_come_out_right_in_every_layout() {
        for together in [true, false] {
            for bt709 in [true, false] {
                let video = Color { bt709, full_range: false };
                assert_eq!(pixel([16, 128, 128], together, video), [0, 0, 0]);
                assert_eq!(pixel([235, 128, 128], together, video), [255, 255, 255]);
                assert_eq!(pixel([255, 128, 128], together, Color { bt709, full_range: true }), [255, 255, 255]);
            }
            // Pure red, as each standard writes it.
            let near = |[r, g, b]: [u8; 3]| r >= 253 && g <= 2 && b <= 2;
            assert!(near(pixel([63, 102, 240], together, Color { bt709: true, full_range: false })));
            assert!(near(pixel([81, 90, 240], together, Color { bt709: false, full_range: false })));
        }
    }

    #[test]
    fn a_picture_that_is_cut_short_is_refused() {
        let planes = Arc::new(Bytes(vec![vec![0; 10], vec![0; 8]], vec![8, 8]));
        assert!(read(&Gpu::default(), &Frame { planes, size: (3, 3), together: true, color: Color { bt709: true, full_range: false } }).is_err());
    }
}
