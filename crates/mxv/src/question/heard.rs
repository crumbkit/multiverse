//! What a person typed at a question. crumbkit reads the answer and says only
//! whether it was yes, so mxv gives it a reader that keeps the line.

use std::io::{self, BufRead, Read};

#[cfg(test)]
mod tests;

/// The most bytes of an answer that count. A longer one asks for no details.
const MOST: usize = 64;

/// A reader that passes on the bytes of `input` and keeps the first of them.
pub(crate) struct Heard<'a, I> {
    /// The person's input.
    input: &'a mut I,
    /// The first bytes that were read, one more than [`MOST`] at most.
    kept: Vec<u8>,
}

impl<'a, I: BufRead> Heard<'a, I> {
    /// Returns the reader of `input`, from which nothing was read.
    pub(crate) const fn new(input: &'a mut I) -> Self {
        Self {
            input,
            kept: Vec::new(),
        }
    }

    /// Reports whether what was read is `d`, in either letter case.
    pub(crate) fn asks_for_details(&self) -> bool {
        self.kept.len() <= MOST && self.kept.trim_ascii().eq_ignore_ascii_case(b"d")
    }

    /// Keeps `read` as far as there is room.
    fn keep(&mut self, read: &[u8]) {
        let room = (MOST + 1).saturating_sub(self.kept.len());
        self.kept.extend(read.iter().take(room));
    }
}

impl<I: BufRead> Read for Heard<'_, I> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.input.read(buffer)?;
        let read: Vec<u8> = buffer.iter().take(count).copied().collect();
        self.keep(&read);
        Ok(count)
    }
}

impl<I: BufRead> BufRead for Heard<'_, I> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.input.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        // The bytes stand in the buffer until they are consumed. Nothing is
        // consumed at the end of the input, where another look at the buffer
        // would wait for the person again.
        if amount > 0 {
            let read = self.input.fill_buf().map(|buffer| {
                let read = buffer.iter().take(amount);
                read.copied().collect::<Vec<u8>>()
            });
            self.keep(&read.unwrap_or_default());
        }
        self.input.consume(amount);
    }
}
