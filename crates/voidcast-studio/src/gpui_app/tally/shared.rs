//! Opt-in Studio tally (VCT1/VCT2). The UI owns one writer on the Windows session's
//! local namespace. No discovery, background thread, socket, or persistent file.
#![cfg(windows)]

use std::{
    ffi::c_void,
    io,
    net::Ipv4Addr,
    ptr::{self, NonNull},
    sync::atomic::{fence, AtomicU32, Ordering},
};

const PAGE_READWRITE: u32 = 4;
const FILE_MAP_WRITE: u32 = 2;
const ERROR_ALREADY_EXISTS: u32 = 183;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
// Keep the original mapping name and a single writer across project changes.
// VCT1 readers map the first 128 bytes; VCT2 readers map the full page.
// An old reader rejects the VCT2 magic rather than reporting a partial show.
pub(super) const SIZE: usize = 160;
type Words = [AtomicU32; SIZE / 4];

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(
        file: *mut c_void,
        attributes: *const c_void,
        protection: u32,
        high: u32,
        low: u32,
        name: *const u16,
    ) -> *mut c_void;
    fn MapViewOfFile(
        mapping: *mut c_void,
        access: u32,
        high: u32,
        low: u32,
        size: usize,
    ) -> *mut c_void;
    fn UnmapViewOfFile(address: *const c_void) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn SetLastError(error: u32);
    fn GetLastError() -> u32;
    fn GetTickCount64() -> u64;
}

pub(super) fn now_ms() -> u64 {
    // SAFETY: no arguments, same monotonic millisecond epoch as the Desk reader.
    unsafe { GetTickCount64() }
}

fn mapping_name(ip: Ipv4Addr) -> String {
    format!(r"Local\VoidCast.Studio.Tally.v1.{ip}.7000")
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain([0]).collect()
}

struct Mapping(NonNull<c_void>);

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: this handle was returned by a successful create/open and is owned only here.
        unsafe { CloseHandle(self.0.as_ptr()) };
    }
}

struct View(NonNull<c_void>);

impl View {
    fn map(mapping: &Mapping, access: u32) -> Result<Self, String> {
        // SAFETY: mapping stays live through the call. Windows holds its own
        // reference while the view exists, even if the handle is closed.
        let address = unsafe { MapViewOfFile(mapping.0.as_ptr(), access, 0, 0, SIZE) };
        NonNull::new(address)
            .map(Self)
            .ok_or_else(|| format!("Cannot map Studio tally: {}", io::Error::last_os_error()))
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: original base address of our one live MapViewOfFile view.
        unsafe { UnmapViewOfFile(self.0.as_ptr()) };
    }
}

pub(super) struct Publisher {
    view: View,
    _mapping: Mapping,
    sequence: u32,
}

impl Publisher {
    pub(super) fn create(ip: Ipv4Addr) -> Result<Self, String> {
        Self::create_named(&mapping_name(ip))
    }

    fn create_named(name: &str) -> Result<Self, String> {
        let name = wide(name);
        // SAFETY: null attributes request default access and a non-inheritable
        // handle. INVALID_HANDLE_VALUE creates a zero-filled pagefile section.
        // Capture last-error even on success: creation may have lost a race.
        let (raw, error) = unsafe {
            SetLastError(0);
            let raw = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                0,
                SIZE as u32,
                name.as_ptr(),
            );
            (raw, GetLastError())
        };
        let mapping = Mapping(NonNull::new(raw).ok_or_else(|| {
            format!(
                "Cannot create Studio tally: {}",
                io::Error::from_raw_os_error(error as i32)
            )
        })?);
        if error == ERROR_ALREADY_EXISTS {
            // Never map, invalidate or overwrite an existing publisher's data.
            return Err("Studio tally already in use for this address".into());
        }
        let view = View::map(&mapping, FILE_MAP_WRITE)?;
        Ok(Self {
            view,
            _mapping: mapping,
            sequence: 0,
        })
    }

    fn words(&self) -> &Words {
        // SAFETY: our writable, page-aligned, zero-initialized SIZE-byte view
        // outlives this borrow. Every u32 bit pattern is valid; accesses are atomic.
        unsafe { self.view.0.cast::<Words>().as_ref() }
    }

    pub(super) fn publish(&mut self, image: &[u8; SIZE]) {
        let words = self.words();
        let odd = self.sequence.wrapping_add(1);
        let even = odd.wrapping_add(1).max(2); // reserve zero for unpublished/closed
        words[0].store(odd.to_le(), Ordering::Relaxed);
        // The busy marker must become visible before any payload change.
        fence(Ordering::SeqCst);
        for (word, bytes) in words[1..].iter().zip(image[4..].chunks_exact(4)) {
            let bytes = [bytes[0], bytes[1], bytes[2], bytes[3]];
            word.store(u32::from_ne_bytes(bytes), Ordering::Relaxed);
        }
        // The payload is already little-endian. Publish only after all payload words.
        words[0].store(even.to_le(), Ordering::Release);
        self.sequence = even;
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        // A reader may still hold a short-lived view. Invalidate it immediately,
        // before the view and then the handle are released by field drop order.
        self.words()[0].store(0, Ordering::Release);
    }
}

#[cfg(test)]
pub(super) fn test_publisher() -> (Publisher, String) {
    let name = tests::fixture_name();
    (Publisher::create_named(&name).unwrap(), name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE_MAP_READ: u32 = 4;

    #[repr(C)]
    #[derive(Default)]
    struct Guid {
        a: u32,
        b: u16,
        c: u16,
        d: [u8; 8],
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoCreateGuid(out: *mut Guid) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    }

    pub(super) fn fixture_name() -> String {
        let mut id = Guid::default();
        // SAFETY: id has the writable Win32 GUID layout.
        assert_eq!(unsafe { CoCreateGuid(&mut id) }, 0);
        let tail = u64::from_be_bytes(id.d);
        format!(
            r"Local\VoidCast.Studio.Tally.fixture.{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            id.a,
            id.b,
            id.c,
            tail >> 48,
            tail & 0xffff_ffff_ffff
        )
    }

    fn reader(name: &str) -> View {
        let name = wide(name);
        // SAFETY: null-terminated private fixture name. No live tally is opened.
        let raw = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) };
        let mapping = Mapping(NonNull::new(raw).expect("open private tally fixture"));
        View::map(&mapping, FILE_MAP_READ).unwrap()
    }

    fn snapshot(view: &View) -> [u8; SIZE] {
        // SAFETY: these tests read exactly SIZE bytes synchronously, with no
        // concurrent publication. A real reader must also validate the seqlock.
        unsafe { view.0.cast::<[u8; SIZE]>().as_ptr().read() }
    }

    #[test]
    fn endpoint_format_is_session_local_and_keeps_wildcard() {
        assert_eq!(
            mapping_name(Ipv4Addr::UNSPECIFIED),
            r"Local\VoidCast.Studio.Tally.v1.0.0.0.0.7000"
        );
        assert_eq!(
            mapping_name(Ipv4Addr::LOCALHOST),
            r"Local\VoidCast.Studio.Tally.v1.127.0.0.1.7000"
        );
    }

    #[test]
    fn private_mapping_rejects_second_writer_and_invalidates_held_view_on_drop() {
        let (mut writer, name) = test_publisher();
        let view = reader(&name);
        assert_eq!(snapshot(&view), [0; SIZE]);

        let mut image: [u8; SIZE] = std::array::from_fn(|i| i as u8);
        image[4..8].copy_from_slice(b"VCT1");
        writer.publish(&image);
        image[..4].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(snapshot(&view), image);
        assert!(Publisher::create_named(&name).is_err());
        assert_eq!(snapshot(&view), image);

        image[4..].fill(0xa5);
        writer.publish(&image);
        image[..4].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(snapshot(&view), image);
        writer.sequence = u32::MAX - 1;
        writer.publish(&image);
        assert_eq!(&snapshot(&view)[..4], &2u32.to_le_bytes());

        drop(writer);
        assert_eq!(&snapshot(&view)[..4], &[0; 4]);
        drop(view);
        let _new_writer = Publisher::create_named(&name).unwrap();
        assert_eq!(snapshot(&reader(&name)), [0; SIZE]);
    }
}
