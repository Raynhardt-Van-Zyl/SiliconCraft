//! Record framing: length, type and payload, with the byte offset every refusal names.

use std::fmt::Display;
use std::io::{ErrorKind, Read};

use super::WHAT;
use crate::gds::*;
use crate::{Refusal, Result};

/// The most null bytes read after `ENDLIB`: 64 MiB, so that a stream without an end is refused. A tool that
/// fills the last block of a file adds less than one block, which has 2048 bytes on tape.
pub(super) const MAX_PADDING: u64 = 64 << 20;

const RECORD_NAMES: &[(u16, &str)] = &[
    (HEADER, "HEADER"),
    (BGNLIB, "BGNLIB"),
    (LIBNAME, "LIBNAME"),
    (UNITS, "UNITS"),
    (ENDLIB, "ENDLIB"),
    (BGNSTR, "BGNSTR"),
    (STRNAME, "STRNAME"),
    (ENDSTR, "ENDSTR"),
    (BOUNDARY, "BOUNDARY"),
    (PATH, "PATH"),
    (SREF, "SREF"),
    (AREF, "AREF"),
    (TEXT, "TEXT"),
    (LAYER, "LAYER"),
    (DATATYPE, "DATATYPE"),
    (WIDTH, "WIDTH"),
    (XY, "XY"),
    (ENDEL, "ENDEL"),
    (SNAME, "SNAME"),
    (COLROW, "COLROW"),
    (TEXTTYPE, "TEXTTYPE"),
    (PRESENTATION, "PRESENTATION"),
    (STRING, "STRING"),
    (STRANS, "STRANS"),
    (MAG, "MAG"),
    (ANGLE, "ANGLE"),
    (REFLIBS, "REFLIBS"),
    (FONTS, "FONTS"),
    (PATHTYPE, "PATHTYPE"),
    (GENERATIONS, "GENERATIONS"),
    (ATTRTABLE, "ATTRTABLE"),
    (ELFLAGS, "ELFLAGS"),
    (PROPATTR, "PROPATTR"),
    (PROPVALUE, "PROPVALUE"),
    (BOX, "BOX"),
    (BOXTYPE, "BOXTYPE"),
    (PLEX, "PLEX"),
    (BGNEXTN, "BGNEXTN"),
    (ENDEXTN, "ENDEXTN"),
    (STRCLASS, "STRCLASS"),
    (FORMAT, "FORMAT"),
    (MASK, "MASK"),
    (ENDMASKS, "ENDMASKS"),
    (LIBDIRSIZE, "LIBDIRSIZE"),
    (SRFNAME, "SRFNAME"),
    (LIBSECUR, "LIBSECUR"),
];

/// The manual's name for a record this reader knows.
pub(super) fn record_name(code: u16) -> &'static str {
    RECORD_NAMES.iter().find(|&&(known, _)| known == code).map_or("record", |&(_, name)| name)
}

pub(super) struct Stream<R> {
    input: R,
    offset: u64,
}

impl<R: Read> Stream<R> {
    pub(super) fn new(input: R) -> Self {
        Self { input, offset: 0 }
    }

    pub(super) fn record(&mut self) -> Result<Record> {
        let offset = self.offset;
        let mut header = [0; 4];
        self.read_complete(&mut header, "record header")?;
        let [a, b, c, d] = header;
        let length = u16::from_be_bytes([a, b]);
        let code = u16::from_be_bytes([c, d]);
        if length < 4 || !length.is_multiple_of(2) {
            return Err(Refusal::invalid(WHAT, format!("at byte {offset}, record {code:#06x} has invalid length {length}")));
        }
        let mut payload = vec![0; usize::from(length) - 4];
        self.read_complete(&mut payload, "record payload")?;
        self.offset = offset.checked_add(u64::from(length)).ok_or(Refusal::overflow(WHAT))?;
        Ok(Record { offset, code, payload })
    }

    pub(super) fn expect(&mut self, code: u16) -> Result<Record> {
        let record = self.record()?;
        record.expect(code)?;
        Ok(record)
    }

    fn read_complete(&mut self, bytes: &mut [u8], description: &str) -> Result<()> {
        self.input.read_exact(bytes).map_err(|error| {
            if error.kind() == ErrorKind::UnexpectedEof {
                Refusal::invalid(WHAT, format!("at byte {}, truncated {description}", self.offset))
            } else {
                Refusal::io(WHAT, format!("at byte {}, reading {description} failed ({error})", self.offset))
            }
        })
    }

    /// Read to the end of the stream, where only null bytes may follow. They are not kept.
    pub(super) fn finish(&mut self) -> Result<()> {
        let start = self.offset;
        let mut buffer = [0; 8192];
        while self.offset - start <= MAX_PADDING {
            let bytes = match self.input.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(count) => &buffer[..count.min(buffer.len())],
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(Refusal::io(WHAT, format!("at byte {}, checking the end of the stream failed ({error})", self.offset))),
            };
            let nulls = bytes.iter().take_while(|&&byte| byte == 0).count();
            self.offset = self.offset.checked_add(nulls as u64).ok_or(Refusal::overflow(WHAT))?;
            if let Some(byte) = bytes.get(nulls) {
                return Err(Refusal::invalid(
                    WHAT,
                    format!("at byte {}, trailing data after ENDLIB: {byte:#04x} where only null bytes may follow", self.offset),
                ));
            }
        }
        Err(Refusal::unsupported(WHAT, format!("at byte {start}, more than {MAX_PADDING} null bytes after ENDLIB")))
    }
}

pub(super) struct Record {
    pub(super) offset: u64,
    pub(super) code: u16,
    pub(super) payload: Vec<u8>,
}

impl Record {
    pub(super) fn expect(&self, expected: u16) -> Result<&Self> {
        if self.code == expected { Ok(self) } else { Err(self.unexpected(record_name(expected))) }
    }

    /// The refusal for this record in a place where the format calls for `wanted`.
    pub(super) fn unexpected(&self, wanted: &str) -> Refusal {
        let found_type = self.code >> 8;
        match RECORD_NAMES.iter().find(|&&(code, _)| code >> 8 == found_type) {
            Some(&(code, name)) if self.code != code => self.invalid(format_args!("{name} has the wrong payload type in record {:#06x}", self.code)),
            Some(&(_, name)) => self.invalid(format_args!("expected {wanted}, found {name}")),
            None => {
                let name = if found_type == 0x15 { "NODE" } else { "record" };
                self.unsupported(format_args!("{name} {:#06x} where {wanted} was required", self.code))
            }
        }
    }

    pub(super) fn fixed<const SIZE: usize>(&self) -> Result<[u8; SIZE]> {
        self.payload.as_slice().try_into().map_err(|_| self.wrong_size(SIZE))
    }

    pub(super) fn wrong_size(&self, size: usize) -> Refusal {
        self.invalid(format_args!("record {:#06x} needs a {size}-byte payload, found {}", self.code, self.payload.len()))
    }

    /// Text without the null byte that pads an odd length.
    pub(super) fn text(&self) -> &[u8] {
        self.payload.strip_suffix(&[0]).unwrap_or(&self.payload)
    }

    pub(super) fn real8(&self) -> Result<[u8; 8]> {
        let bytes = self.fixed::<8>()?;
        if bytes != [0; 8] && bytes[1] & 0xf0 == 0 {
            return Err(self.invalid("Real8 must use a normalized mantissa"));
        }
        Ok(bytes)
    }

    pub(super) fn invalid(&self, message: impl Display) -> Refusal {
        Refusal::invalid(WHAT, format!("at byte {}, {message}", self.offset))
    }

    pub(super) fn unsupported(&self, message: impl Display) -> Refusal {
        Refusal::unsupported(WHAT, format!("at byte {}, {message}", self.offset))
    }
}
