//! Private single-frame transport for the Metal helper. Only the bridge
//! worker owns this mapping. In particular a captured RenderImage must never
//! borrow it: the compositor can keep displaying that image after another poll.
use super::*;
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::ptr::NonNull;
use std::sync::atomic::fence;

// Same upper bound as bridge_frame_bytes and tools/syphon/bridge.mm.
// Each direction has an independent mapping. No per-pad shared buffers.
const CAPACITY: usize = MAX_BRIDGE_PIXELS as usize * 4;

struct Slot(NonNull<u8>);

impl Slot {
    fn create() -> io::Result<(Self, File)> {
        // Darwin names must fit in 31 chars. Only the already-unlinked
        // descriptor is inherited, never a reusable name or a file path.
        let mut nonce = [0u8; 16];
        // SAFETY: nonce is writable for 16 bytes; use 12 to keep the name short.
        unsafe { libc::arc4random_buf(nonce.as_mut_ptr().cast(), 12) };
        let label =
            CString::new(format!("/vc{:024x}", u128::from_le_bytes(nonce))).expect("hexadecimal");
        // SAFETY: label is NUL-terminated and mode is promoted for varargs.
        let fd = unsafe {
            libc::shm_open(
                label.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: shm_open returned a new owned descriptor; it is closed by File.
        let file = unsafe { File::from_raw_fd(fd) };
        // SAFETY: the name refers to the object just created exclusively.
        if unsafe { libc::shm_unlink(label.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        file.set_len(CAPACITY as u64)?;
        // SAFETY: the live descriptor names the unlinked, read/write object
        // sized above. The helper never truncates it. Slot owns the mapping.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                CAPACITY,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if p == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(base) = NonNull::new(p.cast::<u8>()) else {
            // SAFETY: even an unexpected zero address needs a matching unmap.
            unsafe { libc::munmap(p, CAPACITY) };
            return Err(io::Error::other("Invalid frame buffer address"));
        };
        Ok((Self(base), file))
    }

    fn write(&mut self, pixels: &[u8]) -> io::Result<()> {
        if pixels.len() > CAPACITY {
            return Err(io::Error::other("Oversized Syphon upload"));
        }
        // SAFETY: validate the size above. No public slice refers to this
        // mapping. A new request starts only after Metal acknowledged the last.
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), self.0.as_ptr(), pixels.len());
        }
        fence(Ordering::Release);
        Ok(())
    }

    fn read(&self, w: u32, h: u32) -> io::Result<Reply> {
        let size = bridge_frame_bytes(w, h)
            .filter(|&n| n <= CAPACITY)
            .ok_or_else(|| io::Error::other("Invalid Syphon frame size"))?;
        let mut pixels = Vec::<u8>::with_capacity(size);
        fence(Ordering::Acquire);
        // SAFETY: MAPF is sent after waitUntilCompleted. The helper cannot
        // change this slot again before the next poll. Copy into owned memory
        // before returning; no borrowing across processes or another frame.
        unsafe {
            std::ptr::copy_nonoverlapping(self.0.as_ptr(), pixels.as_mut_ptr(), size);
            pixels.set_len(size);
        }
        Ok(Reply::Frame(w, h, pixels))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // SAFETY: one successful mmap per Slot. The helper has its own mapping.
        unsafe { libc::munmap(self.0.as_ptr().cast(), CAPACITY) };
    }
}

pub(super) struct Channel {
    control: UnixStream,
    slot: Option<Slot>,
}

impl Channel {
    pub(super) fn attach(cmd: &mut Command) -> io::Result<Self> {
        let (slot, file) = Slot::create()?;
        let (control, peer) = UnixStream::pair()?;
        control.set_read_timeout(Some(TIMEOUT))?;
        control.set_write_timeout(Some(TIMEOUT))?;
        // Do not touch the command until setup succeeds. A failure here
        // leaves the normal stdin / stdout pipe transport intact.
        cmd.arg("--shared-v1")
            .stdin(Stdio::from(file))
            .stdout(Stdio::from(OwnedFd::from(peer)));
        Ok(Self {
            control,
            slot: Some(slot),
        })
    }

    pub(super) fn negotiate(&mut self) -> io::Result<()> {
        let mut greeting = [0; 12];
        self.control.read_exact(&mut greeting)?;
        match &greeting {
            b"MAP1\0\0\0\0\0\0\0\0" => {
                #[cfg(test)]
                eprintln!("Syphon: negotiated shared frame slot");
            }
            // One child owns the session. If it cannot map its end,
            // keep serving the original protocol on the control socket.
            b"PIPE\0\0\0\0\0\0\0\0" => self.slot = None,
            _ => return Err(io::Error::other("Invalid Syphon handshake")),
        }
        Ok(())
    }

    pub(super) fn exchange(&mut self, request: Request) -> io::Result<Reply> {
        let io = &mut self.control;
        let Some(slot) = &mut self.slot else {
            return super::exchange(&mut &*io, &mut &*io, request);
        };
        match request {
            Request::Program(image) => {
                let (header, bytes) = publication(&image)?;
                slot.write(bytes)?;
                io.write_all(&header)?;
                read_reply(io)
            }
            Request::Poll => {
                io.write_all(b"P")?;
                let mut header = [0u8; 12];
                io.read_exact(&mut header)?;
                match &header[..4] {
                    b"MAPF" => slot.read(
                        u32::from_le_bytes(header[4..8].try_into().unwrap()),
                        u32::from_le_bytes(header[8..12].try_into().unwrap()),
                    ),
                    b"WAIT" | b"IDLE" | b"FAIL" => read_payload(io, header),
                    _ => Err(io::Error::other("Invalid shared Syphon reply")),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn received_pixels_survive_the_next_upload_and_unmap() {
        let frame = {
            let (mut slot, _fd) = Slot::create().unwrap();
            assert!(slot.read(0, 1).is_err());
            assert!(slot.read(4096, 2161).is_err());
            slot.write(&[17, 91, 21, 125]).unwrap();
            let first = slot.read(1, 1).unwrap();
            slot.write(&[80, 30, 160, 13]).unwrap();
            assert_eq!(
                slot.read(1, 1).unwrap(),
                Reply::Frame(1, 1, vec![80, 30, 160, 13])
            );
            first
        };
        assert_eq!(frame, Reply::Frame(1, 1, vec![17, 91, 21, 125]));
    }

    #[test]
    fn mapped_frames_keep_pixels_off_the_control_socket() {
        let (control, mut remote) = UnixStream::pair().unwrap();
        for endpoint in [&control, &remote] {
            endpoint.set_read_timeout(Some(TIMEOUT)).unwrap();
            endpoint.set_write_timeout(Some(TIMEOUT)).unwrap();
        }
        let mut channel = Channel {
            control,
            slot: Some(Slot::create().unwrap().0),
        };
        remote
            .write_all(b"MAP1\0\0\0\0\0\0\0\0SENT\0\0\0\0\0\0\0\0")
            .unwrap();
        channel.negotiate().unwrap();
        let pixels = [0, 9, 21, 35].repeat(64 * 64);
        let image = crate::gpu_preview::bgra_bytes_to_render_image(64, 64, pixels.clone()).unwrap();
        assert_eq!(
            channel.exchange(Request::Program(image)).unwrap(),
            Reply::Sent
        );
        remote.write_all(b"MAPF\x40\0\0\0\x40\0\0\0").unwrap();
        assert_eq!(
            channel.exchange(Request::Poll).unwrap(),
            Reply::Frame(64, 64, pixels)
        );
        let mut request = [0; 10];
        remote.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"S\x40\0\0\0\x40\0\0\0P");

        for header in [
            b"MAPF\x01\0\0\0\0\0\0\0",   // Empty image
            b"MAPF\0\x10\0\0\0\x10\0\0", // Over the slot limit
            b"BGRA\x40\0\0\0\x40\0\0\0", // Inline pixels after MAP1
            b"IDLE\x01\0\0\0\0\0\0\0",
        ] {
            remote.write_all(header).unwrap();
            assert!(channel.exchange(Request::Poll).is_err());
        }
        drop(remote);
        assert!(channel.exchange(Request::Poll).is_err());
    }

    #[test]
    fn socket_fallback_is_explicit_and_rejects_malformed_greetings() {
        for (hello, ok) in [(b"PIPE", true), (b"MAP2", false)] {
            let (control, mut remote) = UnixStream::pair().unwrap();
            let mut channel = Channel {
                control,
                slot: Some(Slot::create().unwrap().0),
            };
            remote.write_all(hello).unwrap();
            remote.write_all(&[0; 8]).unwrap();
            assert_eq!(channel.negotiate().is_ok(), ok);
            if ok {
                assert!(channel.slot.is_none());
                remote.write_all(b"BGRA\x01\0\0\0\x01\0\0\0abcd").unwrap();
                assert_eq!(
                    channel.exchange(Request::Poll).unwrap(),
                    Reply::Frame(1, 1, b"abcd".to_vec())
                );
                let mut request = [0];
                remote.read_exact(&mut request).unwrap();
                assert_eq!(&request, b"P");
            }
        }
    }
}
