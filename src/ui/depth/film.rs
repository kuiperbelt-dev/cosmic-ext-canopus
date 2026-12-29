//! Frames in shared memory, which the compositor puts over the window by itself. A frame that goes through the window's
//! own renderer is copied three times on the way, which a dense screen has no time for.

use std::os::fd::{FromRawFd, OwnedFd};
use std::pin::Pin;
use std::ptr::NonNull;
use std::sync::Arc;
use std::task::{Context, Waker};

use cosmic::cctk::wayland_client::protocol::wl_shm::Format;
use cosmic::iced::platform_specific::shell::subsurface_widget::{
    BufferSource, Shmbuf, SubsurfaceBuffer, SubsurfaceBufferRelease,
};

/// The compositor holds one or two while the next is drawn, and one is kept to show again.
const MOST: usize = 6;

#[derive(Default)]
pub struct Film {
    size: (u32, u32),
    see_through: bool,
    frames: Vec<Frame>,
    /// Shown again when no frame is free.
    last: Option<SubsurfaceBuffer>,
    /// How often that was.
    pub again: usize,
}

struct Frame {
    source: Arc<BufferSource>,
    memory: Mapped,
    /// Until this says so, the compositor may be reading it.
    release: Option<SubsurfaceBufferRelease>,
}

struct Mapped {
    at: NonNull<u8>,
    length: usize,
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: this is the mapping `Frame::new` made, and it is given up only once.
        unsafe { libc::munmap(self.at.as_ptr().cast(), self.length) };
    }
}

impl Frame {
    fn new((width, height): (u32, u32), see_through: bool) -> Option<Frame> {
        let length = width as usize * height as usize * 4;
        // SAFETY: the name ends in a nul byte; the new descriptor is owned by nobody else; the mapping is checked and as
        // long as the file.
        let (fd, at) = unsafe {
            let fd = libc::memfd_create(c"backups-film".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            let raw = std::os::fd::AsRawFd::as_raw_fd(&fd);
            if libc::ftruncate(raw, length as libc::off_t) != 0 {
                return None;
            }
            let access = libc::PROT_READ | libc::PROT_WRITE;
            let at = libc::mmap(
                std::ptr::null_mut(),
                length,
                access,
                libc::MAP_SHARED,
                raw,
                0,
            );
            if at == libc::MAP_FAILED {
                return None;
            }
            (fd, NonNull::new(at.cast())?)
        };
        Some(Frame {
            source: Arc::new(BufferSource::Shm(Shmbuf {
                fd,
                offset: 0,
                width: width as i32,
                height: height as i32,
                stride: width as i32 * 4,
                format: if see_through {
                    Format::Argb8888
                } else {
                    Format::Xrgb8888
                },
            })),
            memory: Mapped { at, length },
            release: None,
        })
    }

    fn is_free(&mut self) -> bool {
        // Not `released`: that one says yes until the buffer comes back.
        let mut context = Context::from_waker(Waker::noop());
        self.release
            .as_mut()
            .is_none_or(|r| Pin::new(r).poll(&mut context).is_ready())
    }
}

impl Film {
    /// Has `draw` fill a frame. When the compositor holds on to all of them, this is the one before; `None` when there is
    /// no memory for one.
    pub fn frame(
        &mut self,
        size: (u32, u32),
        see_through: bool,
        draw: impl FnOnce(&mut [u8]),
    ) -> Option<SubsurfaceBuffer> {
        if (self.size, self.see_through) != (size, see_through) {
            self.end();
            (self.size, self.see_through) = (size, see_through);
        }
        let free = self.frames.iter_mut().position(Frame::is_free);
        let n = match free {
            Some(n) => n,
            None if self.frames.len() < MOST => {
                self.frames.push(Frame::new(size, see_through)?);
                self.frames.len() - 1
            }
            None => {
                self.again += 1;
                return self.last.clone();
            }
        };
        let frame = &mut self.frames[n];
        // SAFETY: the mapping is this long, and nothing else in this process looks at it.
        draw(unsafe {
            std::slice::from_raw_parts_mut(frame.memory.at.as_ptr(), frame.memory.length)
        });
        let (buffer, release) = SubsurfaceBuffer::new(frame.source.clone());
        frame.release = Some(release);
        self.last = Some(buffer.clone());
        Some(buffer)
    }

    /// Gives the memory back.
    pub fn end(&mut self) {
        self.frames.clear();
        self.last = None;
    }
}
