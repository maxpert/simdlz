//! Bytes at the edge of what may be accessed, so that a missing bounds check stops the test: between
//! two unmapped areas, or in a heap allocation of exactly their size, which a sanitizer and Miri
//! watch.

use std::ops::{Deref, DerefMut};

/// What there is around the bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Unmapped memory right before the first byte.
    Before,
    /// Unmapped memory right behind the last byte.
    Behind,
    /// The end of a heap allocation on both sides. Only a sanitizer or Miri notices an access there.
    Heap,
}

/// The edges that there are on this platform.
pub const EDGES: &[Edge] = if cfg!(all(
    any(target_os = "linux", target_os = "macos"),
    not(miri)
)) {
    &[Edge::Before, Edge::Behind, Edge::Heap]
} else {
    &[Edge::Heap]
};

/// Bytes with an [`Edge`]. An access past it by up to 64 KiB is a fault, which ends the test process
/// with a signal.
pub struct Guarded(Memory);

enum Memory {
    #[cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
    Mapped(mapped::Mapping),
    Heap(Box<[u8]>),
}

impl Guarded {
    pub fn new(bytes: &[u8], edge: Edge) -> Guarded {
        Guarded(match edge {
            Edge::Heap => Memory::Heap(bytes.into()),
            #[cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
            _ => Memory::Mapped(mapped::Mapping::new(bytes, edge == Edge::Behind)),
            #[cfg(not(all(any(target_os = "linux", target_os = "macos"), not(miri))))]
            _ => panic!("{edge:?}: not on this platform"),
        })
    }
}

impl Deref for Guarded {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            #[cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
            Memory::Mapped(m) => m.bytes(),
            Memory::Heap(b) => b,
        }
    }
}

impl DerefMut for Guarded {
    fn deref_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            #[cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
            Memory::Mapped(m) => m.bytes_mut(),
            Memory::Heap(b) => b,
        }
    }
}

#[cfg(all(any(target_os = "linux", target_os = "macos"), not(miri)))]
mod mapped {
    use std::ffi::{c_int, c_long, c_void};
    use std::ptr;

    extern "C" {
        // `off_t` is a `long` in this function on Linux and macOS.
        fn mmap(
            at: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: c_long,
        ) -> *mut c_void;
        fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int;
        fn munmap(at: *mut c_void, len: usize) -> c_int;
    }
    const PROT_NONE: c_int = 0;
    const PROT_READ_WRITE: c_int = 3;
    const MAP_PRIVATE_ANON: c_int = if cfg!(target_os = "linux") {
        0x22
    } else {
        0x1002
    };
    /// A multiple of every page size in use.
    const ZONE: usize = 64 * 1024;

    pub struct Mapping {
        base: *mut u8,
        /// All of it: a zone without access, the accessible part, another zone without access.
        total: usize,
        at: usize,
        len: usize,
    }

    impl Mapping {
        pub fn new(bytes: &[u8], at_the_end: bool) -> Mapping {
            let len = bytes.len();
            let room = len.max(1).next_multiple_of(ZONE);
            let total = room + 2 * ZONE;
            // SAFETY: a new mapping at an address that the system chooses. The middle part, whole
            // pages of it, is made accessible, and `len` bytes of that are written.
            unsafe {
                let base = mmap(ptr::null_mut(), total, PROT_NONE, MAP_PRIVATE_ANON, -1, 0);
                assert!(base as isize != -1, "mmap of {total} bytes");
                let base = base.cast::<u8>();
                assert_eq!(mprotect(base.add(ZONE).cast(), room, PROT_READ_WRITE), 0);
                let at = if at_the_end { ZONE + room - len } else { ZONE };
                ptr::copy_nonoverlapping(bytes.as_ptr(), base.add(at), len);
                Mapping {
                    base,
                    total,
                    at,
                    len,
                }
            }
        }
        pub fn bytes(&self) -> &[u8] {
            // SAFETY: `len` accessible, initialised bytes, which live as long as `self`.
            unsafe { std::slice::from_raw_parts(self.base.add(self.at), self.len) }
        }
        pub fn bytes_mut(&mut self) -> &mut [u8] {
            // SAFETY: as in `bytes`, and `self` is borrowed mutably.
            unsafe { std::slice::from_raw_parts_mut(self.base.add(self.at), self.len) }
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the whole mapping, which nothing borrows any more.
            unsafe { munmap(self.base.cast(), self.total) };
        }
    }
}
