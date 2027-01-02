//! Where the reader was in a document, kept for the next time: only for documents for which they asked for it, and
//! nothing else about those. This is the one thing the viewer writes down by itself.
//!
//! The file `mainsheet/places` in the user's state folder has a line for each, the latest first: the document's size,
//! a fingerprint of what is in it, and the page. No name, no title, no date. What is read back from it is checked as
//! if a stranger had written it.

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Documents remembered. The one that was opened longest ago makes room.
const MOST: usize = 200;

/// The most that is read of the file: [`MOST`] lines of three numbers take a sixth of it.
const MOST_BYTES: u64 = 64 << 10;

/// The first line: which program's file this is, and the form of the rest.
const HEAD: &str = "mainsheet places 1";

/// What stands at the end of a line for dark pages.
const DARK: &str = "dark";

/// Only the user may read the file and look into its folder.
const FILE_MODE: u32 = 0o600;
const FOLDER_MODE: u32 = 0o700;

/// What a fingerprint begins with, and what it is multiplied by for each eight bytes: the numbers of the FNV-1a hash of
/// 64 bits, whose multiplier spreads a bit well.
const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;

/// How far the product is turned, so that its upper bits, where a multiplication mixes, count at the lower end of the
/// next one: near half the width, and odd.
const TURN: u32 = 29;

/// Which document it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    size: u64,
    print: u64,
}

impl Mark {
    /// Not a hash that withstands an attacker, and it need not be: a document made to look like another opens at that
    /// one's page.
    fn of(document: &[u8]) -> Self {
        let mix = |hash: u64, word: u64| (hash ^ word).wrapping_mul(PRIME).rotate_left(TURN);
        let (words, rest) = document.as_chunks::<8>();
        let hash = words.iter().fold(BASIS, |hash, word| mix(hash, u64::from_le_bytes(*word)));
        let print = rest.iter().fold(hash, |hash, byte| mix(hash, u64::from(*byte)));
        Self { size: u64::try_from(document.len()).unwrap_or(u64::MAX), print }
    }
}

/// A place: the page, which counts from 0; and of a book how large its letters are, as a step, for with others the page would be another, and whether
/// its pages are dark.
pub type Left = (u32, Option<(u32, bool)>);

/// A document's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    mark: Mark,
    place: Left,
}

impl Entry {
    /// `SIZE FINGERPRINT PAGE`, the page counted from 1; and of a book the step of its letters behind it, and `dark` if its pages are.
    fn read(line: &str) -> Option<Self> {
        let mut parts = line.split(' ');
        let (size, print, page) = (parts.next()?, parts.next()?, parts.next()?);
        let page = page.parse::<u32>().ok()?.checked_sub(1)?;
        let mark = Mark { size: size.parse().ok()?, print: u64::from_str_radix(print, 16).ok()? };
        let step = parts.next().map(str::parse::<u32>).transpose().ok()?;
        let dark = parts.next();
        if dark.is_some_and(|word| word != DARK) {
            return None;
        }
        let look = step.map(|step| (step, dark.is_some()));
        parts.next().is_none().then_some(Self { mark, place: (page, look) })
    }

    fn line(self) -> String {
        let Self { mark: Mark { size, print }, place: (page, look) } = self;
        let look = look.map_or_else(String::new, |(step, is_dark)| {
            format!(" {step}{}{}", if is_dark { " " } else { "" }, if is_dark { DARK } else { "" })
        });
        format!("{size} {print:016x} {}{look}\n", page.saturating_add(1))
    }
}

/// Keeps the place in the document that is open, if it is asked to.
#[derive(Debug, Default)]
pub struct Keeper {
    /// The folder of the file; none if the user has no home.
    folder: Option<PathBuf>,
    /// The document, while its place is kept, and the page written last.
    kept: Option<Entry>,
}

impl Keeper {
    /// One whose file is in `folder`.
    #[must_use]
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self { folder, kept: None }
    }

    /// One whose file is where the user's programs keep such things.
    #[must_use]
    pub fn at_home() -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "the trusted viewer looks for the user's folder"
        )]
        let folder =
            |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let state = folder("XDG_STATE_HOME").or_else(|| Some(folder("HOME")?.join(".local/state")));
        Self::new(state.map(|state| state.join("mainsheet")))
    }

    /// The place to open `document` at, if its place is kept. It goes on being kept then.
    pub fn look(&mut self, document: &[u8]) -> Option<Left> {
        let size = u64::try_from(document.len()).ok()?;
        let mut like = self.read();
        like.retain(|entry| entry.mark.size == size);
        // Most documents end here, and are not gone through for a fingerprint.
        if like.is_empty() {
            return None;
        }
        let mark = Mark::of(document);
        self.kept = like.into_iter().find(|entry| entry.mark == mark);
        self.kept.map(|entry| entry.place)
    }

    /// Whether the place in this document is kept.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.kept.is_some()
    }

    /// Keeps the place in `document` from now on; `place` shows.
    ///
    /// # Errors
    /// Why it cannot be written down; it is not kept then.
    pub fn begin(&mut self, document: &[u8], place: Left) -> Result<(), String> {
        let entry = Entry { mark: Mark::of(document), place };
        self.write(entry.mark, Some(entry))?;
        self.kept = Some(entry);
        Ok(())
    }

    /// Forgets the place in this document, and keeps it no more.
    ///
    /// # Errors
    /// Why it cannot be taken out of the file; it goes on being kept then.
    pub fn end(&mut self) -> Result<(), String> {
        if let Some(entry) = self.kept {
            self.write(entry.mark, None)?;
            self.kept = None;
        }
        Ok(())
    }

    /// `place` was shown. Nothing is written if the place is not kept, or is the same.
    ///
    /// # Errors
    /// Why it cannot be written down.
    pub fn shown(&mut self, place: Left) -> Result<(), String> {
        match self.kept {
            Some(entry) if entry.place != place => {
                let entry = Entry { place, ..entry };
                // Not tried again until the next page, whatever comes of it.
                self.kept = Some(entry);
                self.write(entry.mark, Some(entry))
            }
            _ => Ok(()),
        }
    }

    /// What the file has; a line that cannot be read is none.
    fn read(&self) -> Vec<Entry> {
        let Some(folder) = &self.folder else { return Vec::new() };
        let mut text = String::new();
        #[expect(clippy::disallowed_methods, reason = "the trusted viewer reads its own file")]
        let file = std::fs::File::open(folder.join("places"));
        let read = file.and_then(|file| file.take(MOST_BYTES).read_to_string(&mut text));
        let mut lines = text.lines();
        if read.is_err() || lines.next() != Some(HEAD) {
            return Vec::new();
        }
        lines.filter_map(Entry::read).take(MOST).collect()
    }

    /// Has `entry` at the head of the file instead of what it says of `mark`. The file is replaced as a whole, so that
    /// it is never half written; of two windows that write at the same moment one may lose its place.
    fn write(&self, mark: Mark, entry: Option<Entry>) -> Result<(), String> {
        let folder =
            self.folder.as_deref().ok_or("cannot keep the place: there is no home folder")?;
        let others = self.read().into_iter().filter(|other| other.mark != mark);
        let lines = entry.into_iter().chain(others).take(MOST).map(Entry::line);
        let text = format!("{HEAD}\n{}", lines.collect::<String>());
        replace(folder, &text).map_err(|e| format!("cannot keep the place: {e}"))
    }
}

/// Replaces the file in `folder`, which is made if there is none.
fn replace(folder: &Path, text: &str) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(FOLDER_MODE).create(folder)?;
    let new = folder.join(format!("places.{}", std::process::id()));
    // One that a killed program of the same number left behind.
    let _ignored = std::fs::remove_file(&new);
    #[expect(clippy::disallowed_methods, reason = "the trusted viewer writes its own file")]
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(FILE_MODE).open(&new);
    let written = file.and_then(|mut file| file.write_all(text.as_bytes()));
    written.and_then(|()| std::fs::rename(&new, folder.join("places"))).inspect_err(|_| {
        let _ignored = std::fs::remove_file(&new);
    })
}
