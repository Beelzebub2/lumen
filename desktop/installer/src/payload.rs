//! The Lumen app, packed into the setup by build.rs.
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

static PACKED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lumen.exe.br"));

/// The size of the unpacked app, in bytes.
fn size() -> u64 {
    env!("LUMEN_APP_SIZE").parse().expect("build.rs writes a number")
}

/// Writes the app to `to`, calling `progress` with the share done so far (0 to 1).
pub fn unpack(to: &Path, mut progress: impl FnMut(f32)) -> io::Result<()> {
    let total = size();
    let mut reader = brotli::Decompressor::new(PACKED, 1 << 16);
    let file = File::create(to)?;
    let mut writer = BufWriter::with_capacity(1 << 16, &file);
    let mut buffer = vec![0u8; 1 << 16];
    let mut written = 0u64;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        written += read as u64;
        progress((written as f64 / total as f64).min(1.0) as f32);
    }
    writer.flush()?;
    drop(writer);
    file.sync_all()?;
    if written != total {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("the packed app is damaged ({written} of {total} bytes)"),
        ));
    }
    Ok(())
}
