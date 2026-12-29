//! A queued blocking job can outlive its WebSocket future. Check the original session again
//! at each reader/writer boundary, especially before publishing an incoming temporary file.
use std::io::{self, Read, Write};
use lumen_link::data::Why;
use crate::data::{Failure, Incoming, Result};
use crate::pair_session::Lease;

pub(crate) struct Guarded<T>(pub Lease, pub T);

impl<T> Guarded<T> {
    fn check(&self) -> io::Result<()> {
        self.0.active().then_some(()).ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }
}

impl<T: Read> Read for Guarded<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.1.read(bytes)
    }
}

impl<T: Write> Write for Guarded<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.1.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.1.flush()
    }
}

impl Incoming for Guarded<Box<dyn Incoming>> {
    fn keep(self: Box<Self>) -> Result<String> {
        if !self.0.active() { return Err(Failure::new(Why::NotAllowed)); }
        let Guarded(lease, file) = *self;
        file.keep_if(&|| lease.active())
    }
}
