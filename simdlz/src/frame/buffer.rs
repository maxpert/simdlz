//! Memory for the bytes that a stream has to keep between two calls.

/// The most bytes that wait when the memory grows.
const FEW: usize = 32;

/// Bytes that wait, in memory that is kept and only grows. All of it is initialised once.
pub(super) struct Buffer {
    mem: Vec<u8>,
    /// The bytes that wait are `mem[at..end]`.
    at: usize,
    end: usize,
}

impl Buffer {
    /// Allocates nothing.
    pub(super) fn new() -> Buffer {
        Buffer {
            mem: Vec::new(),
            at: 0,
            end: 0,
        }
    }
    pub(super) fn bytes(&self) -> &[u8] {
        &self.mem[self.at..self.end]
    }
    pub(super) fn len(&self) -> usize {
        self.end - self.at
    }
    pub(super) fn is_empty(&self) -> bool {
        self.at == self.end
    }
    pub(super) fn capacity(&self) -> usize {
        self.mem.capacity()
    }
    /// Makes room for `total` bytes, with the ones that wait. If the memory has to grow, its size at
    /// least doubles, but not past `most`, unless `total` is more.
    fn reserve(&mut self, total: usize, most: usize) {
        if self.mem.len() - self.at >= total {
            return;
        }
        let len = self.len();
        if self.mem.len() >= total {
            self.mem.copy_within(self.at..self.end, 0);
        } else {
            let size = (2 * self.mem.len()).min(most).max(total);
            // The old memory is freed first: never both at once. What waits then is a header or the
            // head of a record, because after that the length of the whole is known.
            let mut few = [0; FEW];
            if let Some(few) = few.get_mut(..len) {
                few.copy_from_slice(self.bytes());
                self.mem = Vec::new();
                self.mem = vec![0; size];
                self.mem[..len].copy_from_slice(few);
            } else {
                debug_assert!(false, "{len} bytes wait and the memory grows");
                self.mem.copy_within(self.at..self.end, 0);
                self.mem.resize(size, 0);
            }
        }
        (self.at, self.end) = (0, len);
    }
    /// The `n` bytes behind the ones that wait. Their values are unspecified. For `most`, see
    /// [`Buffer::reserve`].
    pub(super) fn room(&mut self, n: usize, most: usize) -> &mut [u8] {
        self.reserve(self.len() + n, most);
        &mut self.mem[self.end..][..n]
    }
    /// Adds the first `n` bytes of the last [`Buffer::room`] to the ones that wait.
    pub(super) fn add(&mut self, n: usize) {
        self.end += n;
    }
    /// Adds `b` to the bytes that wait, with room for `total`.
    pub(super) fn push(&mut self, b: &[u8], total: usize, most: usize) {
        self.reserve(total, most);
        self.room(b.len(), most).copy_from_slice(b);
        self.add(b.len());
    }
    /// Drops the first `n` bytes that wait.
    pub(super) fn take(&mut self, n: usize) {
        self.at += n;
        if self.at == self.end {
            self.clear();
        }
    }
    /// Moves as many bytes as fit to the start of `to`, and returns how many.
    pub(super) fn give(&mut self, to: &mut [u8]) -> usize {
        let n = self.len().min(to.len());
        to[..n].copy_from_slice(&self.bytes()[..n]);
        self.take(n);
        n
    }
    pub(super) fn clear(&mut self) {
        (self.at, self.end) = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_in_steps_and_keeps_what_waits() {
        let mut b = Buffer::new();
        b.push(&[1; 50], 100, 1000);
        assert_eq!(b.mem.len(), 100);
        b.push(&[1; 50], 100, 1000);
        b.take(98);
        // Moved to the front: there is room.
        b.push(&[2; 8], 100, 1000);
        assert_eq!((b.mem.len(), b.at, b.end), (100, 0, 10));
        b.push(&[3], 101, 1000);
        assert_eq!(b.mem.len(), 200);
        b.push(&[3], 201, 350);
        assert_eq!(b.mem.len(), 350);
        b.push(&[3; 388], 400, 350);
        assert_eq!(b.mem.len(), 400);
        let want = [&[1; 2][..], &[2; 8], &[3; 390]].concat();
        let mut out = [0; 1000];
        assert_eq!(b.give(&mut out[..7]), 7);
        assert_eq!(b.give(&mut out[7..]), 393);
        assert_eq!(out[..400], want);
        assert!(b.is_empty());
    }
}
