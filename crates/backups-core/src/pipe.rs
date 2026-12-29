//! Pipes to a program that may not answer, such as one behind a dead SSH connection.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::Cancel;

/// One end of a pipe. Waits for the other side for as long as it takes, unless the caller cancels: then it fails, a
/// moment later, with an error that `is_canceled` knows.
pub(crate) struct Pipe<T> {
    pipe: T,
    cancel: Option<Cancel>,
    /// How long an answer may still take after the cancel. Most come at once, and then nothing has to be stopped.
    grace: Duration,
    canceled: Option<Instant>,
}

pub(crate) fn is_canceled(e: &Error) -> bool {
    e.kind() == ErrorKind::TimedOut // Reading and writing a pipe never fails like that by itself.
}

impl<T: AsRawFd> Pipe<T> {
    pub fn new(pipe: T, grace: Duration) -> Result<Self> {
        let fd = pipe.as_raw_fd();
        // SAFETY: plain calls on a descriptor that is open.
        let done = unsafe {
            libc::fcntl(
                fd,
                libc::F_SETFL,
                libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK,
            )
        };
        if done < 0 {
            return Err(Error::last_os_error());
        }
        Ok(Pipe {
            pipe,
            cancel: None,
            grace,
            canceled: None,
        })
    }

    /// Whose cancel counts from now on.
    pub fn heed(&mut self, cancel: Option<&Cancel>) {
        self.cancel = cancel.cloned();
        self.canceled = None;
    }

    fn wait(&mut self, events: libc::c_short) -> Result<()> {
        loop {
            if self.cancel.as_ref().is_some_and(Cancel::is_canceled)
                && self.canceled.get_or_insert_with(Instant::now).elapsed() >= self.grace
            {
                return Err(ErrorKind::TimedOut.into());
            }
            let mut fd = libc::pollfd {
                fd: self.pipe.as_raw_fd(),
                events,
                revents: 0,
            };
            // SAFETY: one valid entry, and the number of entries.
            match unsafe { libc::poll(&mut fd, 1, 50) } {
                0 => {}
                -1 => {
                    let e = Error::last_os_error();
                    if e.kind() != ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn patiently<R>(
        &mut self,
        events: libc::c_short,
        mut step: impl FnMut(&mut T) -> Result<R>,
    ) -> Result<R> {
        loop {
            self.wait(events)?;
            match step(&mut self.pipe) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                done => return done,
            }
        }
    }
}

impl<T: AsRawFd + Read> Read for Pipe<T> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.patiently(libc::POLLIN, |p| p.read(buf))
    }
}

impl<T: AsRawFd + Write> Write for Pipe<T> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.patiently(libc::POLLOUT, |p| p.write(buf))
    }

    fn flush(&mut self) -> Result<()> {
        self.pipe.flush()
    }
}
