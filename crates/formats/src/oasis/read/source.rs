//! The bytes of the file, of its `CBLOCK` records and of the numbers and strings in them.

use std::fmt::{self, Display};
use std::io::{ErrorKind, Read};

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};

use super::{Check, EXPANDED, HELD, Place, Refusal, Result, WHAT, record_name};

const BUFFER_BYTES: usize = 1 << 16;
/// An integer can have any number of bytes. The ones that add nothing are read up to this many.
const MAX_INTEGER_BYTES: u32 = 32;
/// The largest integer read. The full coordinate range takes 85 bits on the finest grid read, and sums of a few such
/// numbers still fit in 128 bits.
const MAX_INTEGER_BITS: u32 = 120;

/// DEFLATE cannot do better: a match gives 258 bytes and takes at least two bits.
const MOST_EXPANSION: u128 = 1032;

/// What a `CBLOCK` record expanded to.
struct Block {
    /// Where the record starts in the file.
    offset: u64,
    bytes: Vec<u8>,
    at: usize,
}

/// A `real`. The kinds that are fractions are exact.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Real {
    Fraction { negative: bool, above: u128, below: u128 },
    Float(f64),
}

impl Display for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fraction { negative, above, below } => {
                let sign = if *negative { "-" } else { "" };
                if *below == 1 { write!(f, "{sign}{above}") } else { write!(f, "{sign}{above}/{below}") }
            }
            Self::Float(value) => write!(f, "{value}"),
        }
    }
}

pub(super) struct Source<R> {
    input: R,
    buffer: Vec<u8>,
    /// The next byte of the buffer, and the first that is not in the check yet.
    at: usize,
    unchecked: usize,
    /// Where the buffer starts in the file.
    offset: u64,
    check: Check,
    block: Option<Block>,
    /// The memory that the import holds, and the bytes that all `CBLOCK` records had.
    held: u64,
    expanded: u64,
    /// The record being read, for messages.
    pub(super) place: Place,
    pub(super) record: &'static str,
    /// Which cell it is in, if any.
    pub(super) cell: Option<String>,
}

impl<R: Read> Source<R> {
    pub(super) fn new(input: R) -> Self {
        Self {
            input,
            buffer: Vec::new(),
            at: 0,
            unchecked: 0,
            offset: 0,
            check: Check::new(),
            block: None,
            held: 0,
            expanded: 0,
            place: Place::from(0),
            record: "the file",
            cell: None,
        }
    }

    /// The number of bytes read from the file, which is also the offset of the next one.
    pub(super) fn offset(&self) -> u64 {
        self.offset.saturating_add(self.at as u64)
    }

    fn here(&self) -> Place {
        match &self.block {
            Some(block) => Place { byte: block.offset, inside: Some(block.at as u64) },
            None => Place::from(self.offset()),
        }
    }

    /// Read a record number and remember where it is. Leaves a `CBLOCK` when all its bytes are read.
    pub(super) fn next_record(&mut self) -> Result<u64> {
        if self.block.as_ref().is_some_and(|block| block.at == block.bytes.len()) {
            self.block = None;
        }
        self.place = self.here();
        self.record = "the next record";
        let number = self.count()?;
        self.record = record_name(number).ok_or_else(|| self.invalid(format_args!("record number {number} is not defined")))?;
        Ok(number)
    }

    /// Bytes that can be read without another look at the file: at least one, or none at the end.
    fn available(&mut self) -> Result<&[u8]> {
        if let Some(block) = &self.block {
            return Ok(block.bytes.get(block.at..).unwrap_or_default());
        }
        if self.at == self.buffer.len() {
            self.check.add(self.buffer.get(self.unchecked..).unwrap_or_default());
            self.offset = self.offset.saturating_add(self.buffer.len() as u64);
            (self.at, self.unchecked) = (0, 0);
            self.buffer.resize(BUFFER_BYTES, 0);
            let read = loop {
                match self.input.read(&mut self.buffer) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    other => break other,
                }
            };
            self.buffer.truncate(*read.as_ref().unwrap_or(&0));
            read.map_err(|error| Refusal::io(WHAT, format!("at byte {}: {error}", self.offset)))?;
        }
        Ok(self.buffer.get(self.at..).unwrap_or_default())
    }

    fn advance(&mut self, count: usize) {
        match &mut self.block {
            Some(block) => block.at += count,
            None => self.at += count,
        }
    }

    fn ended(&self) -> Refusal {
        self.invalid(if self.block.is_some() { "the CBLOCK ends inside the record" } else { "the file ends inside the record" })
    }

    pub(super) fn byte(&mut self) -> Result<u8> {
        let Some(&byte) = self.available()?.first() else {
            return Err(self.ended());
        };
        self.advance(1);
        Ok(byte)
    }

    /// Hand the next bytes to `take`, piece by piece.
    fn pieces(&mut self, count: u64, mut take: impl FnMut(&[u8])) -> Result<()> {
        let mut left = count;
        while left > 0 {
            let piece = self.available()?;
            let piece = piece.get(..usize::try_from(left).unwrap_or(usize::MAX)).unwrap_or(piece);
            if piece.is_empty() {
                return Err(self.ended());
            }
            take(piece);
            let length = piece.len();
            self.advance(length);
            left -= length as u64;
        }
        Ok(())
    }

    pub(super) fn skip(&mut self, count: u64) -> Result<()> {
        self.pieces(count, |_| {})
    }

    /// The next bytes. The memory grows with what is there, not with the number that the file claims.
    pub(super) fn bytes(&mut self, count: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.pieces(count, |piece| bytes.extend_from_slice(piece))?;
        Ok(bytes)
    }

    pub(super) fn unsigned(&mut self) -> Result<u128> {
        let mut value = 0;
        for index in 0..MAX_INTEGER_BYTES {
            let byte = self.byte()?;
            let group = byte & 0x7f;
            let shift = 7 * index;
            if group != 0 {
                if shift + (u8::BITS - group.leading_zeros()) > MAX_INTEGER_BITS {
                    return Err(self.unsupported(format_args!("an integer of more than {MAX_INTEGER_BITS} bits")));
                }
                value |= u128::from(group) << shift;
            }
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(self.unsupported(format_args!("an integer of more than {MAX_INTEGER_BYTES} bytes")))
    }

    /// An integer that counts or numbers something.
    pub(super) fn count(&mut self) -> Result<u64> {
        let value = self.unsigned()?;
        u64::try_from(value).map_err(|_| self.unsupported(format_args!("the count or number {value}, which is beyond 64 bits")))
    }

    /// A size in steps of the grid.
    pub(super) fn length(&mut self) -> Result<i128> {
        // The largest integer read is far below the largest i128.
        self.unsigned().map(|value| value as i128)
    }

    pub(super) fn signed(&mut self) -> Result<i128> {
        let value = self.unsigned()?;
        let size = (value >> 1) as i128;
        Ok(if value & 1 == 1 { -size } else { size })
    }

    pub(super) fn real(&mut self) -> Result<Real> {
        let kind = self.count()?;
        self.real_of(kind)
    }

    /// The rest of a real whose kind was read.
    pub(super) fn real_of(&mut self, kind: u64) -> Result<Real> {
        let negative = kind % 2 == 1;
        let (above, below) = match kind {
            0 | 1 => (self.unsigned()?, 1),
            2 | 3 => (1, self.unsigned()?),
            4 | 5 => (self.unsigned()?, self.unsigned()?),
            6 => return Ok(Real::Float(f32::from_le_bytes(self.array()?).into())),
            7 => return Ok(Real::Float(f64::from_le_bytes(self.array()?))),
            _ => return Err(self.invalid(format_args!("a real of the undefined type {kind}"))),
        };
        if below == 0 {
            return Err(self.invalid("a real with the denominator 0"));
        }
        Ok(Real::Fraction { negative, above, below })
    }

    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        for byte in &mut bytes {
            *byte = self.byte()?;
        }
        Ok(bytes)
    }

    /// A string that the design keeps, of printable ASCII characters.
    pub(super) fn text(&mut self, what: &str, is_allowed: impl Fn(&[u8]) -> bool, needs: &str) -> Result<String> {
        let length = self.count()?;
        let bytes = self.bytes(length)?;
        self.hold(length, 1, "characters")?;
        if !is_allowed(&bytes) {
            return Err(self.invalid(format_args!("{what} must have {needs}")));
        }
        String::from_utf8(bytes).map_err(|error| self.invalid(error))
    }

    pub(super) fn skip_string(&mut self) -> Result<()> {
        let length = self.count()?;
        self.skip(length)
    }

    /// Take the memory for a number of things that the import is going to hold, before it makes them. Things that have
    /// bytes of their own in the file are taken one by one after those bytes, because more bytes allow more memory.
    pub(super) fn hold(&mut self, count: u64, each: u64, what: &str) -> Result<()> {
        self.check_room(count, each, what)?;
        self.held = self.held.saturating_add(count.saturating_mul(each));
        Ok(())
    }

    /// Check that there is memory for things that the import holds for a short time.
    pub(super) fn check_room(&self, count: u64, each: u64, what: &str) -> Result<()> {
        if HELD.has(u128::from(self.held) + u128::from(count) * u128::from(each), self.offset()) {
            return Ok(());
        }
        Err(self.unsupported(format_args!(
            "{count} more {what}: the import would need more than {} MiB of memory plus {} bytes for each byte of the file read so far",
            HELD.base >> 20,
            HELD.per_byte
        )))
    }

    /// Expand the `CBLOCK` record whose number was read. The next records come from it.
    pub(super) fn open_block(&mut self) -> Result<()> {
        let kind = self.count()?;
        if kind != 0 {
            return Err(self.unsupported(format_args!("compression type {kind}, which is not DEFLATE (0)")));
        }
        let (expanded, compressed) = (self.count()?, self.count()?);
        let bytes = self.bytes(compressed)?;
        if u128::from(expanded) > MOST_EXPANSION * (u128::from(compressed) + 1) {
            return Err(self.invalid(format_args!("{compressed} compressed bytes cannot expand to {expanded}")));
        }
        self.expanded = self.expanded.saturating_add(expanded);
        if !EXPANDED.has(self.expanded.into(), self.offset()) {
            return Err(self.unsupported(format_args!(
                "{expanded} more bytes from a CBLOCK; together they may have {} MiB plus {} bytes for each byte of the file read so far",
                EXPANDED.base >> 20,
                EXPANDED.per_byte
            )));
        }
        let Some(bytes) = usize::try_from(expanded).ok().and_then(|size| inflate(&bytes, size)) else {
            return Err(self.invalid(format_args!("its {compressed} bytes are not DEFLATE data that expands to exactly {expanded} bytes")));
        };
        self.block = Some(Block { offset: self.place.byte, bytes, at: 0 });
        Ok(())
    }

    /// The check over the file up to here.
    pub(super) fn check(&mut self) -> Check {
        let mut check = self.check;
        check.add(self.buffer.get(self.unchecked..self.at).unwrap_or_default());
        check
    }

    /// Start the check at the next byte.
    pub(super) fn start_check(&mut self) {
        self.check = Check::new();
        self.unchecked = self.at;
    }

    pub(super) fn expect_end_of_file(&mut self) -> Result<()> {
        if self.available()?.is_empty() { Ok(()) } else { Err(self.invalid("the file goes on after it")) }
    }

    /// Let messages name another record than the last one read.
    pub(super) fn move_to(&mut self, place: Place, record: &'static str, cell: Option<String>) {
        (self.place, self.record, self.cell) = (place, record, cell);
    }

    /// Say where in the file something was refused.
    pub(super) fn locate(&self, refusal: Refusal) -> Refusal {
        match refusal {
            Refusal::Invalid { reason, .. } => self.invalid(reason),
            other => self.locate_overflow(other),
        }
    }

    /// The same for numbers that became too large to calculate with. Other refusals of this module have their place.
    pub(super) fn locate_overflow(&self, refusal: Refusal) -> Refusal {
        match refusal {
            Refusal::Overflow { .. } => self.unsupported("coordinates or distances that are too large to calculate with"),
            other => other,
        }
    }

    pub(super) fn invalid(&self, reason: impl Display) -> Refusal {
        Refusal::invalid(WHAT, self.located(reason))
    }

    pub(super) fn unsupported(&self, reason: impl Display) -> Refusal {
        Refusal::unsupported(WHAT, self.located(reason))
    }

    fn located(&self, reason: impl Display) -> String {
        let within = self.cell.as_ref().map(|cell| format!(" in {cell}")).unwrap_or_default();
        format!("{}{within}, {}: {reason}", self.place, self.record)
    }
}

/// The bytes that DEFLATE data expands to, if they are as many as expected and nothing is left over.
fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut state = Box::<DecompressorOxide>::default();
    let mut bytes = Vec::new();
    let (mut read, mut written) = (0, 0);
    loop {
        // Grow with the output, so that a wrong size takes no memory.
        bytes.resize(size.min((2 * written).max(BUFFER_BYTES)), 0);
        let rest = data.get(read..)?;
        let (status, consumed, produced) = decompress(&mut state, rest, &mut bytes, written, TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
        read += consumed;
        written += produced;
        match status {
            TINFLStatus::Done => return (read == data.len() && written == size).then_some(bytes),
            TINFLStatus::HasMoreOutput if bytes.len() < size => {}
            _ => return None,
        }
    }
}
