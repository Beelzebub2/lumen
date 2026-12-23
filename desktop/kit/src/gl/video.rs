//! Draws decoded pictures into a window: the decoder's planes become textures, and a shader turns them into the
//! window's colours at the size they are shown in.

use std::sync::Arc;

use egui_glow::glow::{self, HasContext};

/// Decoded pixels, wherever the decoder keeps them. They stay as they are for as long as this lives.
pub trait Planes: Send + Sync {
    /// The bytes of one plane, and how many of them a row takes.
    fn plane(&self, index: usize) -> (&[u8], usize);
}

/// A decoded picture: a plane of brightness at full size, and the colour at half of it.
#[derive(Clone)]
pub struct Frame {
    pub planes: Arc<dyn Planes>,
    pub size: (u32, u32),
    /// Both colour channels alternate in one plane (NV12), instead of having one each (I420).
    pub together: bool,
    pub color: Color,
}

impl Frame {
    pub fn width(&self) -> u32 {
        self.size.0
    }

    pub fn height(&self) -> u32 {
        self.size.1
    }

    /// The size of the colour planes.
    pub(super) fn half(&self) -> (u32, u32) {
        (self.size.0.div_ceil(2), self.size.1.div_ceil(2))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub bt709: bool,
    pub full_range: bool,
}

impl Color {
    /// How to turn brightness and colour, each 0 to 1, into red, green and blue: subtract the first, then multiply
    /// by the second, given column by column.
    pub(super) fn to_rgb(self) -> ([f32; 3], [f32; 9]) {
        let (red, blue) = if self.bt709 { (0.2126, 0.0722) } else { (0.299, 0.114) };
        let green = 1.0 - red - blue;
        let (low, light, chroma) = if self.full_range { (0.0, 1.0, 1.0) } else { (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0) };
        let (from_u, from_v) = (2.0 * (1.0 - blue) * chroma, 2.0 * (1.0 - red) * chroma);
        let matrix = [light, light, light, 0.0, -from_u * blue / green, from_u, from_v, -from_v * red / green, 0.0];
        ([low, 128.0 / 255.0, 128.0 / 255.0], matrix)
    }
}

const VERTEX: &str = "#version 300 es
out vec2 at;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    at = vec2(corner.x, 1.0 - corner.y);
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}";

const PICTURE: &str = "#version 300 es
precision highp float;
uniform sampler2D light;
uniform sampler2D first;
uniform sampler2D second;
uniform bool together;
uniform vec3 low;
uniform mat3 rgb;
in vec2 at;
out vec4 color;
void main() {
    vec2 tint = together ? texture(first, at).rg : vec2(texture(first, at).r, texture(second, at).r);
    color = vec4(clamp(rgb * (vec3(texture(light, at).r, tint) - low), 0.0, 1.0), 1.0);
}";

/// Keeps what is inside a rounded rectangle and clears the rest.
const CORNERS: &str = "#version 300 es
precision highp float;
uniform vec2 size;
uniform float radius;
out vec4 color;
void main() {
    vec2 away = abs(gl_FragCoord.xy - size * 0.5) - (size * 0.5 - radius);
    color = vec4(clamp(radius - length(max(away, 0.0)) + 0.5, 0.0, 1.0));
}";

/// Lumen's own drawing on a window, next to the interface's.
pub struct Extras {
    picture: glow::Program,
    corners: glow::Program,
    vertices: glow::VertexArray,
    textures: [glow::Texture; 3],
    /// What the textures hold now.
    shown: Option<Arc<dyn Planes>>,
}

impl Extras {
    pub fn new(gl: &glow::Context) -> Result<Extras, String> {
        unsafe {
            let mut textures = Vec::new();
            for _ in 0..3 {
                textures.push(gl.create_texture()?);
            }
            Ok(Extras {
                picture: program(gl, PICTURE)?,
                corners: program(gl, CORNERS)?,
                vertices: gl.create_vertex_array()?,
                textures: [textures[0], textures[1], textures[2]],
                shown: None,
            })
        }
    }

    /// Draws `frame` over the whole viewport, which is `drawn` pixels high.
    pub fn draw(&mut self, gl: &glow::Context, frame: &Frame, drawn: i32) {
        // Shown at less than half its size, a picture would shimmer without smaller versions to take pixels from.
        let small = drawn * 2 < frame.size.1 as i32;
        if !self.shown.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &frame.planes)) {
            self.upload(gl, frame);
            self.shown = Some(Arc::clone(&frame.planes));
        }
        let (low, matrix) = frame.color.to_rgb();
        unsafe {
            gl.disable(glow::BLEND);
            gl.use_program(Some(self.picture));
            for (index, name) in ["light", "first", "second"].into_iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + index as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(self.textures[index]));
                if small && !(frame.together && index == 2) {
                    gl.generate_mipmap(glow::TEXTURE_2D);
                }
                let shrink = if small { glow::LINEAR_MIPMAP_LINEAR } else { glow::LINEAR };
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, shrink as i32);
                gl.uniform_1_i32(gl.get_uniform_location(self.picture, name).as_ref(), index as i32);
            }
            gl.uniform_1_i32(gl.get_uniform_location(self.picture, "together").as_ref(), frame.together.into());
            gl.uniform_3_f32_slice(gl.get_uniform_location(self.picture, "low").as_ref(), &low);
            gl.uniform_matrix_3_f32_slice(gl.get_uniform_location(self.picture, "rgb").as_ref(), false, &matrix);
            gl.bind_vertex_array(Some(self.vertices));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::BLEND);
        }
    }

    fn upload(&self, gl: &glow::Context, frame: &Frame) {
        let half = frame.half();
        let planes: &[((u32, u32), i32)] = if frame.together { &[(frame.size, 1), (half, 2)] } else { &[(frame.size, 1), (half, 1), (half, 1)] };
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            for (index, ((width, height), samples)) in planes.iter().copied().enumerate() {
                let (bytes, row) = frame.planes.plane(index);
                if bytes.len() < needed((width, height), samples, row) {
                    log::warn!("A decoded picture is smaller than it says");
                    continue;
                }
                let (stored, format) = if samples == 2 { (glow::RG8, glow::RG) } else { (glow::R8, glow::RED) };
                gl.bind_texture(glow::TEXTURE_2D, Some(self.textures[index]));
                for (name, value) in [(glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_MAG_FILTER, glow::LINEAR)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, row as i32 / samples);
                let pixels = glow::PixelUnpackData::Slice(Some(bytes));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, stored as i32, width as i32, height as i32, 0, format, glow::UNSIGNED_BYTE, pixels);
            }
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        }
    }

    /// Rounds the corners of a finished window of this size.
    pub fn round(&self, gl: &glow::Context, (width, height): (u32, u32), radius: f32) {
        let (width, height, side) = (width as i32, height as i32, radius.ceil() as i32);
        unsafe {
            gl.viewport(0, 0, width, height);
            gl.enable(glow::SCISSOR_TEST);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ZERO, glow::SRC_ALPHA);
            gl.use_program(Some(self.corners));
            gl.uniform_2_f32(gl.get_uniform_location(self.corners, "size").as_ref(), width as f32, height as f32);
            gl.uniform_1_f32(gl.get_uniform_location(self.corners, "radius").as_ref(), radius);
            gl.bind_vertex_array(Some(self.vertices));
            for (x, y) in [(0, 0), (width - side, 0), (0, height - side), (width - side, height - side)] {
                gl.scissor(x, y, side, side);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_vertex_array(None);
        }
    }
}

/// How many bytes a plane of this size takes; its last row may end early.
pub(super) fn needed((width, height): (u32, u32), samples: i32, row: usize) -> usize {
    row * (height as usize).saturating_sub(1) + width as usize * samples as usize
}

fn program(gl: &glow::Context, fragment: &str) -> Result<glow::Program, String> {
    unsafe {
        let program = gl.create_program()?;
        for (kind, source) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, fragment)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, source);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(format!("shader: {}", gl.get_shader_info_log(shader)));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(format!("shader: {}", gl.get_program_info_log(program)));
        }
        Ok(program)
    }
}
