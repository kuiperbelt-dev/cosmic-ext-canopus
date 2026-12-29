//! A program that runs to its end, or to the end of the time it has: SSH can wait for good on a server that answers
//! and then hangs, and whatever SSH started can hold its output open after it.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, Output};
use std::time::{Duration, Instant};

use super::stop;
use crate::Cancel;

/// How long one SSH or one `ssh-keygen` may take.
pub(super) const PATIENCE: Duration = Duration::from_secs(60);

/// How long the output is still read after the program ended.
const LINGER: Duration = Duration::from_secs(2);

/// Gives `child` its `input` and reads what it prints until it ends, for `patience` at most. The child must lead a
/// session of its own: what is left of its group is ended with it. `cancel` ends it at once.
pub(super) fn to_the_end(
    mut child: Child,
    input: &[u8],
    patience: Duration,
    cancel: &Cancel,
) -> io::Result<Output> {
    let id = child.id() as i32;
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let pipes = [
        stdin.as_ref().map(AsRawFd::as_raw_fd),
        stdout.as_ref().map(AsRawFd::as_raw_fd),
        stderr.as_ref().map(AsRawFd::as_raw_fd),
    ];
    for fd in pipes.into_iter().flatten() {
        // SAFETY: plain calls on a descriptor that is open.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
    let (mut written, mut out, mut err) = (0, Vec::new(), Vec::new());
    let start = Instant::now();
    let mut ended = None;
    let mut cut = false;
    let status = loop {
        if let Some(pipe) = &mut stdin {
            match pipe.write(&input[written..]) {
                Ok(n) => written += n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                // A program that ends without reading is told by its status.
                Err(_) => written = input.len(),
            }
            if written == input.len() {
                stdin = None;
            }
        }
        take(&mut stdout, &mut out);
        take(&mut stderr, &mut err);
        if ended.is_none() {
            ended = child.try_wait()?.map(|status| (status, Instant::now()));
        }
        let late = start.elapsed() >= patience || cancel.is_canceled();
        match ended {
            Some((status, at))
                if (stdout.is_none() && stderr.is_none()) || late || at.elapsed() >= LINGER =>
            {
                break status;
            }
            Some(_) => {}
            None if late => {
                cut = true;
                break stop(&mut child, Duration::from_secs(2))?;
            }
            None => {}
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    take(&mut stdout, &mut out);
    take(&mut stderr, &mut err);
    if cut || stdout.is_some() || stderr.is_some() {
        // SAFETY: a plain call. What the child started is in the group that has its number.
        unsafe { libc::kill(-id, libc::SIGKILL) };
    }
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}

/// What can be read without waiting. The pipe is let go at its end.
fn take(pipe: &mut Option<impl Read>, into: &mut Vec<u8>) {
    let Some(open) = pipe else { return };
    let mut some = [0; 4096];
    // Not without end, for a program that never stops printing.
    for _ in 0..256 {
        match open.read(&mut some) {
            Ok(0) => {
                *pipe = None;
                return;
            }
            Ok(n) => into.extend_from_slice(&some[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => {
                *pipe = None;
                return;
            }
        }
        if into.len() > 1 << 20 {
            into.drain(..into.len() - (1 << 19));
        }
    }
}
