//! Bounded byte ring buffer for terminal scrollback replay.

use std::collections::VecDeque;

/// Default per-session PTY scrollback buffer capacity (256 KiB).
pub const DEFAULT_SCROLLBACK_BYTES: usize = 256 * 1024;

/// Fixed-capacity FIFO byte ring buffer retaining the most recent terminal output.
#[derive(Debug, Clone)]
pub struct RingBuffer {
    buf: VecDeque<u8>,
    capacity: usize,
}

impl RingBuffer {
    /// Construct a new ring buffer with `capacity` bytes (minimum 1 byte).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            buf: VecDeque::with_capacity(cap.min(DEFAULT_SCROLLBACK_BYTES)),
            capacity: cap,
        }
    }

    /// Append raw PTY output bytes, evicting the oldest bytes if capacity is exceeded.
    pub fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if bytes.len() >= self.capacity {
            self.buf.clear();
            let tail = &bytes[bytes.len() - self.capacity..];
            self.buf.extend(tail.iter().copied());
            return;
        }

        let overflow = self
            .buf
            .len()
            .saturating_add(bytes.len())
            .saturating_sub(self.capacity);
        if overflow > 0 {
            self.buf.drain(..overflow);
        }
        self.buf.extend(bytes.iter().copied());
    }

    /// Copy the retained scrollback bytes in chronological order.
    #[must_use]
    pub fn snapshot(&self) -> Vec<u8> {
        let (front, back) = self.buf.as_slices();
        let mut out = Vec::with_capacity(self.buf.len());
        out.extend_from_slice(front);
        out.extend_from_slice(back);
        out
    }

    /// Number of bytes currently buffered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns `true` if no bytes are currently buffered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Configured maximum capacity in bytes.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Discard all buffered bytes.
    pub fn clear(&mut self) {
        self.buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_evicts_oldest_bytes_and_handles_oversized_push() {
        let mut ring = RingBuffer::new(8);
        assert!(ring.is_empty());
        assert_eq!(ring.capacity(), 8);

        ring.push(b"abcd");
        assert_eq!(ring.snapshot(), b"abcd");

        ring.push(b"efgh");
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.snapshot(), b"abcdefgh");

        ring.push(b"123");
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.snapshot(), b"defgh123");

        ring.push(b"0123456789XY");
        assert_eq!(ring.len(), 8);
        assert_eq!(ring.snapshot(), b"456789XY");

        ring.clear();
        assert!(ring.is_empty());
    }
}
