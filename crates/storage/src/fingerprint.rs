//! The length and SHA-256 of a document, which stand for its contents.
//!
//! A save has to know whether a file still holds what it held before. Fingerprints answer that without
//! keeping the text of the design in memory: files and documents are read and written in pieces.

use std::fs::{self, File};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// How much of a file is in memory at a time.
const PIECE: usize = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fingerprint {
    pub(crate) bytes: u64,
    #[serde(with = "hexadecimal")]
    sha256: [u8; 32],
}

impl Fingerprint {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        Self { bytes: bytes.len() as u64, sha256: Sha256::digest(bytes).into() }
    }

    /// The fingerprint of what `write` writes, which is not kept.
    pub(crate) fn of_written(write: impl FnOnce(&mut Output<io::Sink>) -> io::Result<()>) -> io::Result<Self> {
        Self::while_writing(io::sink(), write)
    }

    /// Pass on to `target` what `write` writes, and return its fingerprint.
    pub(crate) fn while_writing<W: Write>(target: W, write: impl FnOnce(&mut Output<W>) -> io::Result<()>) -> io::Result<Self> {
        let mut output = BufWriter::with_capacity(PIECE, Digesting { target, bytes: 0, sha256: Sha256::new() });
        write(&mut output)?;
        let Digesting { bytes, sha256, .. } = output.into_inner().map_err(io::IntoInnerError::into_error)?;
        Ok(Self { bytes, sha256: sha256.finalize().into() })
    }

    /// The fingerprint of a regular file, or `None` where nothing exists.
    pub(crate) fn of_file(path: &Path) -> io::Result<Option<Self>> {
        Self::of_opened(path, |_| File::open(path))
    }

    /// As [`Self::of_file`], but fail if the system would not let the file be removed now, or replaced if
    /// `replace` is set. Only Windows ties that to the file: it keeps a file that another program has open
    /// without sharing its removal, and does not replace one that is read-only. Elsewhere it takes no more
    /// than the right to change the folder.
    pub(crate) fn of_expendable_file(path: &Path, replace: bool) -> io::Result<Option<Self>> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const GENERIC_READ: u32 = 0x8000_0000;
            const DELETE: u32 = 0x0001_0000;
            Self::of_opened(path, |metadata| {
                if replace && metadata.permissions().readonly() {
                    return Err(io::Error::other("the file is read-only"));
                }
                fs::OpenOptions::new().access_mode(GENERIC_READ | DELETE).open(path)
            })
        }
        #[cfg(not(windows))]
        {
            let _ = replace;
            Self::of_file(path)
        }
    }

    fn of_opened(path: &Path, open: impl FnOnce(&fs::Metadata) -> io::Result<File>) -> io::Result<Option<Self>> {
        let metadata = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(metadata) if !metadata.is_file() => return Err(not_a_regular_file()),
            Ok(metadata) => metadata,
        };
        let mut file = open(&metadata)?;
        let mut piece = vec![0; PIECE];
        let mut digest = Digesting { target: io::sink(), bytes: 0, sha256: Sha256::new() };
        loop {
            match file.read(&mut piece) {
                Ok(0) => return Ok(Some(Self { bytes: digest.bytes, sha256: digest.sha256.finalize().into() })),
                Ok(length) => digest.write_all(piece.get(..length).unwrap_or_default())?,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

pub(crate) fn not_a_regular_file() -> io::Error {
    io::Error::other("not a regular file")
}

/// Where a document is written to.
pub(crate) type Output<W> = BufWriter<Digesting<W>>;

/// Counts and digests what passes through.
pub(crate) struct Digesting<W> {
    target: W,
    bytes: u64,
    sha256: Sha256,
}

impl<W: Write> Write for Digesting<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = self.target.write(bytes)?;
        self.sha256.update(bytes.get(..length).unwrap_or_default());
        self.bytes += length as u64;
        Ok(length)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.target.flush()
    }
}

/// A digest as 64 hexadecimal digits.
mod hexadecimal {
    use std::fmt::Write;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub(super) fn serialize<S: Serializer>(digest: &[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
        let mut text = String::with_capacity(64);
        for byte in digest {
            // Writing to a string cannot fail.
            let _ = write!(text, "{byte:02x}");
        }
        serializer.serialize_str(&text)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let text = String::deserialize(deserializer)?;
        parse(&text).ok_or_else(|| D::Error::custom(format!("{text:?} is not a SHA-256 of 64 hexadecimal digits")))
    }

    fn parse(text: &str) -> Option<[u8; 32]> {
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut digest = [0; 32];
        for (index, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(text.get(2 * index..2 * index + 2)?, 16).ok()?;
        }
        Some(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From the examples of FIPS 180-2.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_fingerprint_is_the_same_however_the_bytes_arrive() -> Result<(), Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!("siliconcraft-storage-fingerprint-{}", std::process::id()));
        for length in [0, 1, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE + 5] {
            let bytes: Vec<u8> = (0..length).map(|index| (index % 251) as u8).collect();
            let expected = Fingerprint::of(&bytes);
            assert_eq!(expected.bytes, length as u64);
            let in_pieces = |output: &mut dyn Write| bytes.chunks(777).try_for_each(|piece| output.write_all(piece));
            assert_eq!(Fingerprint::of_written(|output| in_pieces(output))?, expected);
            let mut copy = Vec::new();
            assert_eq!(Fingerprint::while_writing(&mut copy, |output| in_pieces(output))?, expected);
            assert_eq!(copy, bytes);
            fs::write(&path, &bytes)?;
            assert_eq!(Fingerprint::of_file(&path)?, Some(expected));
            assert_eq!(Fingerprint::of_expendable_file(&path, true)?, Some(expected));
        }
        fs::remove_file(&path)?;
        assert_eq!(Fingerprint::of_file(&path)?, None);
        assert_eq!(Fingerprint::of_expendable_file(&path, true)?, None);
        assert!(Fingerprint::of_file(&std::env::temp_dir()).is_err(), "a folder");
        Ok(())
    }

    #[test]
    fn a_fingerprint_is_stored_as_text_and_read_strictly() -> Result<(), serde_json::Error> {
        let stored = format!(r#"{{"bytes":3,"sha256":"{ABC}"}}"#);
        assert_eq!(serde_json::to_string(&Fingerprint::of(b"abc"))?, stored);
        assert_eq!(serde_json::from_str::<Fingerprint>(&stored)?, Fingerprint::of(b"abc"));
        for damaged in
            [stored.replace("ba78", "ba7"), stored.replace("ba78", "+a78"), stored.replace("ba78", "za78"), stored.replace("ba78", "\u{e9}78")]
        {
            assert!(serde_json::from_str::<Fingerprint>(&damaged).is_err(), "{damaged}");
        }
        Ok(())
    }

    #[test]
    fn a_failed_write_is_an_error() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        // The bytes only reach the target when the buffer is emptied at the end.
        let result = Fingerprint::while_writing(Full, |output| output.write_all(b"abc"));
        assert_eq!(result.map_err(|e| e.kind()), Err(ErrorKind::StorageFull));
    }
}
