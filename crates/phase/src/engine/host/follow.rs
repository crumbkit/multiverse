//! A follower of a process's log file, which reads the complete lines that
//! the process writes as the file grows.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use crate::engine::host::last::start_of_last;
use crate::engine::probe::LogLines;
use crate::record::store;

/// The most bytes of a log that one [`LogFollower::lines`] reads.
pub const MOST_FOLLOW_BYTES: u64 = 1024 * 1024;

/// A log file that is read as it grows. It holds a partial last line until
/// its line break arrives, and starts again at the file's start when the
/// file becomes shorter than what it has read, as when a cap empties it.
#[derive(Debug)]
pub struct LogFollower {
    /// The log's path.
    path: PathBuf,
    /// The open log, positioned after the last byte read, or `None` while
    /// the log does not exist.
    file: Option<File>,
    /// The bytes after the last line break, which wait for the rest of
    /// their line.
    partial: Vec<u8>,
    /// The length of the open log at the last look. A log only grows, so a
    /// shorter one has been emptied.
    seen: u64,
}

impl LogFollower {
    /// Opens the log at `path` at its start.
    ///
    /// # Errors
    ///
    /// Returns the error of opening the log, such as
    /// [`io::ErrorKind::NotFound`] when it does not exist.
    pub fn from_start(path: &Path) -> io::Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            file: Some(store::open(path)?),
            partial: Vec::new(),
            seen: 0,
        })
    }

    /// Opens the log at `path` at its end, or returns `None` when it does
    /// not exist.
    ///
    /// # Errors
    ///
    /// Returns the error of opening the log or of seeking to its end.
    pub fn at_end(path: &Path) -> io::Result<Option<Self>> {
        let mut file = match store::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let seen = file.seek(SeekFrom::End(0))?;
        Ok(Some(Self {
            path: path.to_path_buf(),
            file: Some(file),
            partial: Vec::new(),
            seen,
        }))
    }

    /// Opens the log at `path` at its end. A log that does not exist yet
    /// counts as empty, and is read from its start once it appears.
    ///
    /// # Errors
    ///
    /// Returns the error of opening an existing log or of seeking to its
    /// end.
    pub fn at_end_or_empty(path: &Path) -> io::Result<Self> {
        Ok(Self::at_end(path)?.unwrap_or_else(|| Self {
            path: path.to_path_buf(),
            file: None,
            partial: Vec::new(),
            seen: 0,
        }))
    }

    /// Opens the log at `path` after its first `position` bytes. A log that
    /// does not exist yet counts as empty, and one that has become shorter
    /// is read from its start.
    ///
    /// # Errors
    ///
    /// Returns the error of opening an existing log or of seeking in it.
    pub(crate) fn after(path: &Path, position: u64) -> io::Result<Self> {
        let mut follower = Self::at_end_or_empty(path)?;
        if let Some(file) = &mut follower.file {
            file.seek(SeekFrom::Start(position))?;
        }
        Ok(follower)
    }

    /// Returns the log's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the offset in the log up to which the follower has read, or
    /// 0 while the log does not exist.
    ///
    /// # Errors
    ///
    /// Returns the error of reading the open file's position.
    pub fn position(&mut self) -> io::Result<u64> {
        self.file
            .as_mut()
            .map_or(Ok(0), |file| file.stream_position())
    }

    /// Moves the follower back from its position to the start of the last
    /// `lines` lines before it, so that it reads them again, and returns
    /// where it then is. An unfinished last line counts as one of them, and
    /// the follower moves to its start even when `lines` is 0, so it never
    /// starts inside a line. When `most` is given and the lines hold more
    /// bytes, it moves back only that many, which may be inside a line. The
    /// search reads the log backwards one block at a time, and stops, leaving
    /// the follower where it was, once `cancelled` returns true. Returns
    /// `None` when the log no longer holds the bytes that the search reads,
    /// because it has been emptied.
    ///
    /// # Errors
    ///
    /// Returns the error that kept the log from being read.
    pub(crate) fn back_to_last(
        &mut self,
        lines: usize,
        most: Option<u64>,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<Option<u64>> {
        let Some(file) = &mut self.file else {
            return Ok(Some(0));
        };
        let end = file.stream_position()?;
        let floor = most.map_or(0, |most| end.saturating_sub(most));
        match start_of_last(file, lines, floor..end, cancelled) {
            Ok(start) => {
                self.seek(start)?;
                Ok(Some(start))
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Moves the follower to the offset `position` of the open log, holding
    /// no unfinished line.
    ///
    /// # Errors
    ///
    /// Returns the error of seeking in the open log.
    pub(crate) fn seek(&mut self, position: u64) -> io::Result<()> {
        self.partial.clear();
        if let Some(file) = &mut self.file {
            file.seek(SeekFrom::Start(position))?;
        }
        Ok(())
    }

    /// Returns the next complete lines of the open log as
    /// [`LogFollower::lines`] does, but reads no byte at or after the offset
    /// `end`, and never moves to another file. Returns `None` when the log
    /// has been emptied, and [`LogFollower::lines`] then starts at its start.
    ///
    /// # Errors
    ///
    /// Returns the error that kept the log from being read.
    pub(crate) fn lines_before(&mut self, end: u64) -> io::Result<Option<Vec<String>>> {
        let Some(file) = &mut self.file else {
            return Ok(Some(Vec::new()));
        };
        let position = file.stream_position()?;
        let length = file.metadata()?.len();
        if length < self.seen.max(position) {
            return Ok(None);
        }
        self.seen = length;
        self.fill(end.saturating_sub(position))?;
        Ok(Some(self.split()))
    }

    /// Returns the unfinished last line that the follower holds and keeps, or
    /// `None` when it holds none.
    pub(crate) fn partial(&self) -> Option<Cow<'_, str>> {
        (!self.partial.is_empty()).then(|| String::from_utf8_lossy(&self.partial))
    }

    /// Returns the unfinished last line that the follower holds, or `None`
    /// when it holds none, and holds nothing afterwards.
    pub fn take_partial(&mut self) -> Option<String> {
        (!self.partial.is_empty())
            .then(|| String::from_utf8_lossy(&std::mem::take(&mut self.partial)).into_owned())
    }

    /// Returns the complete lines written since the last read, without
    /// their line endings, up to [`MOST_FOLLOW_BYTES`] bytes of them; the
    /// rest waits for the next read. A line longer than
    /// [`MOST_FOLLOW_BYTES`] comes back in parts of at most that many
    /// bytes. When the log becomes shorter than what was read, as when a
    /// cap empties it, the next read starts at its start. When the follower
    /// has read all of its open file and the path now names another file,
    /// as after the log is renamed and a new one is created, the follower
    /// returns the old file's unfinished last line, if any, and the next
    /// read starts at the new file's start.
    ///
    /// # Errors
    ///
    /// Returns the error that kept the log from being read.
    pub fn lines(&mut self) -> io::Result<Vec<String>> {
        let file = match &mut self.file {
            Some(file) => file,
            None => match store::open(&self.path) {
                Ok(file) => self.file.insert(file),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(error) => return Err(error),
            },
        };
        let position = file.stream_position()?;
        let length = file.metadata()?.len();
        if length < self.seen.max(position) {
            // A cap emptied the log, so the next line starts at its start.
            file.seek(SeekFrom::Start(0))?;
            self.partial.clear();
        }
        self.seen = length;
        let drained = self.fill(u64::MAX)?;
        let replaced = drained
            && match &self.file {
                Some(file) => replaced(file, &self.path)?,
                None => false,
            };
        let mut lines = self.split();
        if replaced && let Some(rest) = self.take_partial() {
            lines.push(rest);
        }
        if replaced {
            self.file = None;
            self.seen = 0;
        }
        Ok(lines)
    }

    /// Reads at most `most` bytes of the open log after those that the
    /// follower holds, and reports whether the log had fewer to read. The
    /// follower never holds more than [`MOST_FOLLOW_BYTES`] bytes in all.
    fn fill(&mut self, most: u64) -> io::Result<bool> {
        let Some(file) = &mut self.file else {
            return Ok(true);
        };
        let held = u64::try_from(self.partial.len()).unwrap_or(u64::MAX);
        let room = MOST_FOLLOW_BYTES.saturating_sub(held).min(most);
        let mut bytes = Vec::new();
        file.take(room).read_to_end(&mut bytes)?;
        self.partial.extend_from_slice(&bytes);
        Ok(u64::try_from(bytes.len()).unwrap_or(u64::MAX) < room)
    }

    /// Takes the complete lines out of the bytes that the follower holds,
    /// and the unfinished line too once it fills the follower.
    fn split(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(end) = self.partial.iter().rposition(|byte| *byte == b'\n') {
            let rest = self.partial.split_off(end + 1);
            let complete = std::mem::replace(&mut self.partial, rest);
            lines.extend(
                String::from_utf8_lossy(&complete)
                    .lines()
                    .map(str::to_owned),
            );
        }
        if u64::try_from(self.partial.len()).unwrap_or(u64::MAX) >= MOST_FOLLOW_BYTES {
            lines.extend(self.take_partial());
        }
        lines
    }

    /// Returns the last complete lines of the log, up to its current end,
    /// once the reader is done with it. When more than
    /// [`MOST_FOLLOW_BYTES`] bytes are unread, the follower skips to the
    /// last [`MOST_FOLLOW_BYTES`] bytes and drops the piece of a line that
    /// the skip lands inside, so the lines end at the log's end.
    ///
    /// # Errors
    ///
    /// Returns the error that kept the log from being read.
    pub fn rest(&mut self) -> io::Result<Vec<String>> {
        let file = match &mut self.file {
            Some(file) => file,
            None => match store::open(&self.path) {
                Ok(file) => self.file.insert(file),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(error) => return Err(error),
            },
        };
        let position = file.stream_position()?;
        let length = file.metadata()?.len();
        let from = length.saturating_sub(MOST_FOLLOW_BYTES);
        let Some(before) = from.checked_sub(1).filter(|_| from > position) else {
            return self.lines();
        };
        // The skip may land inside a line, whose first piece is no whole
        // line and is dropped. It lands on a line's start when the byte
        // before it ends a line.
        file.seek(SeekFrom::Start(before))?;
        let mut byte = [0_u8];
        file.read_exact(&mut byte)?;
        let at_line_start = byte == *b"\n";
        // The skip already allows for a log that became shorter.
        self.seen = length;
        self.partial.clear();
        let mut lines = self.lines()?;
        if !at_line_start && !lines.is_empty() {
            lines.remove(0);
        }
        Ok(lines)
    }
}

/// Returns how many bytes the log at `path` holds, or 0 when it does not
/// exist or cannot be read.
pub(crate) fn length(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |log| log.len())
}

/// Reports whether `path` names a file other than the open `file`. A path
/// that names no file is not a replacement, because the follower keeps
/// reading its open file until a new one appears.
fn replaced(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let open = file.metadata()?;
    match std::fs::metadata(path) {
        Ok(named) => Ok((named.dev(), named.ino()) != (open.dev(), open.ino())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

impl LogLines for LogFollower {
    fn new_lines(&mut self) -> io::Result<Vec<String>> {
        self.lines()
    }
}
