//! Reading the cells of a LEF file.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::io::Read;

use siliconcraft_database::{AbstractDefinition, CellClass, Geometry, PinAttributes, PinDefinition, PinDirection, PinShape, PinUse, Symmetry};
use siliconcraft_geometry::{Path, PathEnd, Point, Rect};
use siliconcraft_pdk::LayerId;

use super::findings::{Finding, Findings};
use super::limits::{Budget, LIMITS, Limits};
use super::number::{is_number, nanometres};
use super::scan::{Fault, Scanner, Token};
use super::{CLASSES, DIRECTIONS, LefLayer, LefLibrary, MAX_POINTS, SHAPES, USES, covered, is_name, is_segment, shown};
use crate::{Refusal, Result};

const WHAT: &str = "formats::read_lef";
/// How many layers without a mapping one refusal lists.
const LISTED_LAYERS: usize = 64;

/// One part of the fixed form of a statement that is counted and not kept. The form is checked, because a
/// missing semicolon would otherwise hide the next statement.
#[derive(Debug, Clone, Copy)]
enum Part {
    Number,
    /// A whole number from 1.
    Count,
    Name,
    Text,
    OneOf(&'static [&'static str]),
    /// `OXIDE1` to `OXIDE32`.
    Oxide,
    /// The statement may end here.
    Optional,
}

type Form = (&'static str, &'static [Part]);

const SWITCH: Part = Part::OneOf(&["ON", "OFF"]);
const LAYER_WORD: Part = Part::OneOf(&["LAYER"]);
/// A value, for one layer or for all.
const PER_LAYER: &[Part] = &[Part::Number, Part::Optional, LAYER_WORD, Part::Name];

/// Single statements of the technology part.
const IN_TECHNOLOGY: &[Form] = &[
    ("MANUFACTURINGGRID", &[Part::Number]),
    ("USEMINSPACING", &[Part::OneOf(&["OBS", "PIN"]), SWITCH]),
    ("CLEARANCEMEASURE", &[Part::OneOf(&["MAXXY", "EUCLIDEAN"])]),
    ("MAXVIASTACK", &[Part::Count, Part::Optional, Part::OneOf(&["RANGE"]), Part::Name, Part::Name]),
    ("NOWIREEXTENSIONATPIN", &[SWITCH]),
    ("FIXEDMASK", &[]),
];

const COUNTED_ON_MACRO: &[Form] =
    &[("EEQ", &[Part::Name]), ("LEQ", &[Part::Name]), ("SOURCE", &[Part::OneOf(&["USER", "GENERATE", "BLOCK"])]), ("FIXEDMASK", &[])];

const COUNTED_ON_PIN: &[Form] = &[
    ("TAPERRULE", &[Part::Name]),
    ("NETEXPR", &[Part::Text]),
    ("SUPPLYSENSITIVITY", &[Part::Name]),
    ("GROUNDSENSITIVITY", &[Part::Name]),
    ("MUSTJOIN", &[Part::Name]),
    ("ANTENNAMODEL", &[Part::Oxide]),
    ("ANTENNASIZE", PER_LAYER),
    ("ANTENNAMETALAREA", PER_LAYER),
    ("ANTENNAMETALLENGTH", PER_LAYER),
    ("ANTENNAPARTIALMETALAREA", PER_LAYER),
    ("ANTENNAPARTIALMETALSIDEAREA", PER_LAYER),
    ("ANTENNAPARTIALCUTAREA", PER_LAYER),
    ("ANTENNADIFFAREA", PER_LAYER),
    ("ANTENNAGATEAREA", PER_LAYER),
    ("ANTENNAMAXAREACAR", PER_LAYER),
    ("ANTENNAMAXSIDEAREACAR", PER_LAYER),
    ("ANTENNAMAXCUTCAR", PER_LAYER),
];

const COUNTED_ON_PORT: &[Form] = &[("CLASS", &[Part::OneOf(&["NONE", "CORE", "BUMP"])])];

/// The other statements of a `MACRO` and of a `PIN`. With the counted ones, these words cannot be the name of
/// a property there.
const MACRO_WORDS: &[&str] = &["CLASS", "FOREIGN", "ORIGIN", "SIZE", "SYMMETRY", "SITE", "PIN", "OBS", "DENSITY", "PROPERTY"];
const PIN_WORDS: &[&str] = &["DIRECTION", "USE", "SHAPE", "PORT", "PROPERTY"];

/// The blocks of the technology part, with what they are called in a report, and whether they have a name.
const BLOCKS: &[(&str, &str, bool)] = &[
    ("UNITS", "UNITS", false),
    ("PROPERTYDEFINITIONS", "PROPERTYDEFINITIONS", false),
    ("SPACING", "SPACING", false),
    ("LAYER", "LAYER definition", true),
    ("VIA", "VIA definition", true),
    ("VIARULE", "VIARULE definition", true),
    ("NONDEFAULTRULE", "NONDEFAULTRULE definition", true),
    ("SITE", "SITE definition", true),
];

/// Read the cells of a LEF file as abstracts. The table in `docs/lef-abstracts.md` lists every statement.
///
/// `layers` says for each LEF layer in a `PORT` or `OBS` which native layer it is, or that its geometry is left
/// out. Names are compared exactly. A layer that is not in it refuses the import, and one refusal lists all of
/// them.
///
/// ## Coordinates
///
/// A definition uses the coordinates of the cell's layout structure as far as the file gives them. With a
/// coordinate M in the file, the `ORIGIN` O and the point F of `FOREIGN`, `M + O` is where M is when the cell
/// is placed with its lower left corner on (0, 0), and `M + O + F` is where it is in the layout structure.
///
/// - `FOREIGN` with a point, or without one beside an `ORIGIN` of 0: coordinates are moved by `O + F`, the outline
///   starts at F, and [`AbstractDefinition::foreign`] is the name.
/// - Otherwise the coordinates stay as they are in the file, and the outline starts at `-O`. A `FOREIGN` without
///   a point beside another `ORIGIN` is counted as not kept, because programs disagree on what it means.
///
/// So the lower left corner of the outline is what lands on the placement point of a cell.
///
/// ## What is kept another way
///
/// `PATH` becomes a wire with half-width ends. The copies of an `ITERATE` statement become separate shapes, the
/// first of the two counts running fastest. A `POLYGON` loses repeated points and spikes, runs counter-clockwise,
/// and becomes rectangles if it is axis-parallel and touches itself.
///
/// Lengths are decimal micrometres. One that is not a whole number of nanometres is refused, and so is a
/// coordinate outside `i64`. Every refusal names the line on which its statement starts.
///
/// The technology part is counted in [`LefLibrary::unsupported`] and not applied or compared: technology comes from
/// the PDK package. A file without a `MACRO` is refused for the same reason.
pub fn read_lef<R: Read>(input: R, layers: &BTreeMap<String, LefLayer>) -> Result<LefLibrary> {
    read_within(input, layers, LIMITS)
}

pub(super) fn read_within<R: Read>(input: R, layers: &BTreeMap<String, LefLayer>, limits: Limits) -> Result<LefLibrary> {
    let mut text = Vec::new();
    // One byte more than allowed shows that there is more.
    input.take(limits.text.saturating_add(1)).read_to_end(&mut text).map_err(|error| Refusal::io(WHAT, error.to_string()))?;
    if text.len() as u64 > limits.text {
        return Err(Refusal::unsupported(WHAT, format!("the file has more than {} bytes, which is the limit", limits.text)));
    }
    if text.starts_with(b"\xef\xbb\xbf") {
        return Err(Refusal::unsupported(WHAT, "at line 1: the file starts with a UTF-8 byte order mark. Save it as plain ASCII"));
    }
    let mut reader = Reader {
        scanner: Scanner::new(&text),
        place: Place::default(),
        layers,
        budget: Budget::new(limits),
        findings: Findings::default(),
        header: Header::default(),
        used_layers: Names::default(),
        natives: BTreeMap::new(),
        unmapped: Vec::new(),
        points: Vec::new(),
    };
    let macros = reader.read_library()?;
    reader.check_mapped()?;
    let (warnings, unsupported) = reader.findings.report();
    Ok(LefLibrary { macros, warnings, unsupported })
}

/// Where the reader is, for refusals and reports.
#[derive(Debug, Clone, Copy, Default)]
struct Place<'a> {
    /// The line on which the statement starts.
    line: u64,
    cell: Option<&'a str>,
    pin: Option<&'a str>,
    /// The first word of the statement, or nothing at the start of one.
    statement: &'a str,
}

impl Place<'_> {
    fn describe(&self) -> String {
        let mut text = format!("at line {}", self.line);
        if let Some(cell) = self.cell {
            text.push_str(&format!(" in macro {}", shown(cell)));
        }
        if let Some(pin) = self.pin {
            text.push_str(&format!(", pin {}", shown(pin)));
        }
        text
    }
}

/// What the statements before the first `MACRO` say about names.
#[derive(Default)]
struct Header {
    /// The digit after `5.`.
    version: Option<u8>,
    case_sensitive: Option<bool>,
    bus_characters: Option<[u8; 2]>,
    divider: Option<u8>,
    macros_began: bool,
}

impl Header {
    /// Whether names that differ only in case may be one name. From version 5.6 they never are, unless the file
    /// says so.
    fn may_ignore_case(&self) -> bool {
        self.case_sensitive.map_or(self.version.is_none_or(|minor| minor < 6), |sensitive| !sensitive)
    }
}

/// Names of one kind, each once.
#[derive(Default)]
struct Names<'a> {
    exact: BTreeSet<&'a str>,
    /// In lower case, with the spelling in the file. Only filled when case may not matter.
    folded: BTreeMap<String, &'a str>,
}

impl<'a> Names<'a> {
    /// Add a name. Returns whether it is new, or the other spelling that it could be the same name as.
    fn add(&mut self, name: &'a str, ignore_case: bool) -> std::result::Result<bool, &'a str> {
        let new = self.exact.insert(name);
        if new
            && ignore_case
            && let Some(other) = self.folded.insert(name.to_ascii_lowercase(), name)
        {
            return Err(other);
        }
        Ok(new)
    }
}

/// What to do with the geometry on a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Keep(LayerId),
    LeaveOut,
    /// Not in the map. The import will be refused, after the reader has found the others.
    Unmapped,
}

/// The layer and width that the next shapes of a block are drawn with.
#[derive(Clone, Copy)]
struct Pen<'a> {
    layer: &'a str,
    target: Target,
    width: Option<i64>,
}

/// The shapes of a block, with the line of the statement of each.
#[derive(Default)]
struct Drawn {
    shapes: Vec<(LayerId, Geometry)>,
    lines: Vec<u64>,
}

/// A `FOREIGN` statement.
struct Foreign<'a> {
    name: &'a str,
    at: Option<Point>,
    line: u64,
}

/// The parts of a `MACRO`, as they are in the file. `ORIGIN` and `FOREIGN` move all of them, wherever they stand.
#[derive(Default)]
struct Macro<'a> {
    class: Option<CellClass>,
    foreign: Option<Foreign<'a>>,
    origin: Option<Point>,
    size: Option<Point>,
    symmetry: Option<Symmetry>,
    sites: Vec<String>,
    pins: Vec<Pin<'a>>,
    obstructions: Drawn,
}

struct Pin<'a> {
    name: &'a str,
    attributes: PinAttributes,
    ports: Vec<Drawn>,
}

struct Reader<'a> {
    scanner: Scanner<'a>,
    place: Place<'a>,
    layers: &'a BTreeMap<String, LefLayer>,
    budget: Budget,
    findings: Findings<'a>,
    header: Header,
    used_layers: Names<'a>,
    /// The LEF name that each native layer has in this file.
    natives: BTreeMap<LayerId, &'a str>,
    /// Layers without a mapping, with the line of the first use.
    unmapped: Vec<(&'a str, u64)>,
    /// The points of the statement being read.
    points: Vec<Point>,
}

impl<'a> Reader<'a> {
    fn reason(&self, reason: impl Display) -> String {
        let place = self.place.describe();
        match self.place.statement {
            "" => format!("{place}: {reason}"),
            statement => format!("{place}: {}: {reason}", shown(statement).trim_matches('"')),
        }
    }

    /// The refusal of text that breaks a rule of the format.
    fn invalid(&self, reason: impl Display) -> Refusal {
        Refusal::invalid(WHAT, self.reason(reason))
    }

    /// The refusal of a statement that the design cannot hold.
    fn unsupported(&self, reason: impl Display) -> Refusal {
        Refusal::unsupported(WHAT, self.reason(reason))
    }

    fn expected(&self, wanted: &str, found: Token<'_>) -> Refusal {
        let cut = if found == Token::End { ", so the file may be cut off" } else { "" };
        self.invalid(format_args!("expected {wanted}, found {found}{cut}"))
    }

    fn found(&mut self, finding: Finding<'a>) {
        let place = self.place;
        self.findings.add(finding, place.line, || place.describe());
    }

    fn not_kept(&mut self, statement: &'static str, on: Option<&'static str>) {
        self.found(Finding::NotKept { statement, on });
    }

    fn token(&mut self) -> Result<Token<'a>> {
        self.scanner.token().map_err(|fault| self.fault(fault))
    }

    fn fault(&mut self, Fault { line, reason }: Fault) -> Refusal {
        if self.place.statement.is_empty() {
            self.place.line = line;
        }
        self.invalid(reason)
    }

    /// The first word of the next statement in a block, or the `END` of the block.
    fn statement(&mut self, block: &str) -> Result<&'a str> {
        match self.begin()? {
            Token::Word(word) => Ok(word),
            Token::End => Err(self.invalid(format_args!("the file ends inside a {block}, so it may be cut off"))),
            other => Err(self.expected("a statement", other)),
        }
    }

    /// Start a statement with the next token.
    fn begin(&mut self) -> Result<Token<'a>> {
        self.place.statement = "";
        let token = self.token()?;
        self.place.line = self.scanner.line();
        if let Token::Word(word) = token {
            self.place.statement = word;
        }
        Ok(token)
    }

    /// The refusal of a statement that is in none of the tables.
    fn unknown(&mut self, block: &str) -> Refusal {
        let word = std::mem::take(&mut self.place.statement);
        let hint = if word.bytes().any(|byte| byte.is_ascii_lowercase()) { ". Statements are read in upper case only" } else { "" };
        self.unsupported(format_args!(
            "the statement {} in {block} is not supported, and skipping it could change what the rest means{hint}",
            shown(word)
        ))
    }

    fn word(&mut self, wanted: &str) -> Result<&'a str> {
        match self.token()? {
            Token::Word(word) => Ok(word),
            other => Err(self.expected(wanted, other)),
        }
    }

    fn keyword(&mut self, wanted: &'static str) -> Result<()> {
        match self.token()? {
            Token::Word(word) if word == wanted => Ok(()),
            other => Err(self.expected(wanted, other)),
        }
    }

    fn semicolon(&mut self) -> Result<()> {
        match self.token()? {
            Token::Semicolon => Ok(()),
            other => Err(self.expected("\";\"", other)),
        }
    }

    fn name(&mut self, wanted: &str) -> Result<&'a str> {
        let name = self.word(wanted)?;
        if !is_name(name) {
            return Err(self.invalid(format_args!("{} is not {wanted}: it cannot be END or end with a backslash", shown(name))));
        }
        Ok(name)
    }

    fn length(&mut self) -> Result<i64> {
        let word = self.word("a number")?;
        self.to_nanometres(word)
    }

    fn to_nanometres(&self, word: &str) -> Result<i64> {
        nanometres(word).map_err(|fault| {
            // Quotes only help to see where a word that is no number starts and ends.
            let word = if is_number(word) { shown(word).replace('"', "") } else { shown(word) };
            self.invalid(format_args!("{word} {fault}"))
        })
    }

    fn point(&mut self) -> Result<Point> {
        Ok(Point { x: self.length()?, y: self.length()? })
    }

    /// Fill what a statement sets, which may stand once in a block.
    fn set<T>(&self, slot: &mut Option<T>, value: T, block: &str) -> Result<()> {
        if slot.replace(value).is_some() {
            return Err(self.invalid(format_args!("a second one in one {block}")));
        }
        Ok(())
    }

    /// The words up to the semicolon as an entry of a table.
    fn one_of<T: Copy>(&mut self, table: &[(T, &'static str)]) -> Result<T> {
        let mut words = self.word("a value")?.to_owned();
        loop {
            match self.token()? {
                Token::Semicolon => break,
                // No entry has more than two words.
                Token::Word(word) if !words.contains(' ') => words = format!("{words} {word}"),
                other => return Err(self.expected("\";\"", other)),
            }
        }
        let found = table.iter().find(|(_, known)| *known == words).map(|&(value, _)| value);
        found.ok_or_else(|| self.invalid(format_args!("{} is not one of {}", shown(&words), listing(table.iter().map(|&(_, words)| words)))))
    }

    /// Read the rest of a statement that is not kept, if it has the form that the format gives it.
    fn form(&mut self, form: &[Part]) -> Result<()> {
        let mut parts = form.iter().copied();
        loop {
            let token = self.token()?;
            let mut part = parts.next();
            if matches!(part, Some(Part::Optional)) {
                if token == Token::Semicolon {
                    return Ok(());
                }
                part = parts.next();
            }
            let (fits, wanted) = match (part, token) {
                (None, Token::Semicolon) => return Ok(()),
                (None, _) => (false, "\";\"".to_owned()),
                (Some(Part::Text), token) => (matches!(token, Token::Text(_)), "a string".to_owned()),
                (Some(part), token) => {
                    let fits = |test: &dyn Fn(&str) -> bool| matches!(token, Token::Word(word) if test(word));
                    match part {
                        Part::Number => (fits(&is_number), "a number".to_owned()),
                        Part::Count => (fits(&|word| word.parse::<u32>().is_ok_and(|count| count > 0)), "a whole number from 1".to_owned()),
                        Part::Name => (fits(&is_name), "a name".to_owned()),
                        Part::OneOf(words) => (fits(&|word| words.contains(&word)), listing(words.iter().copied())),
                        Part::Oxide => (fits(&is_oxide), "OXIDE1 to OXIDE32".to_owned()),
                        Part::Text | Part::Optional => (false, "a string".to_owned()),
                    }
                }
            };
            if !fits {
                return Err(self.expected(&wanted, token));
            }
        }
    }

    /// Read a statement if it is in the table of those that are counted.
    fn counted(&mut self, table: &'static [Form], word: &str, on: Option<&'static str>) -> Result<bool> {
        let Some(&(name, form)) = table.iter().find(|(name, _)| *name == word) else {
            return Ok(false);
        };
        self.form(form)?;
        self.not_kept(name, on);
        Ok(true)
    }

    /// Count the properties of a `PROPERTY` statement: pairs of a name and a value. The name of a statement is
    /// not accepted as the name of a property, because a semicolon may be missing before it.
    fn property(&mut self, on: &'static str, words: &[&str], counted: &[Form]) -> Result<()> {
        let mut first = true;
        loop {
            let name = match self.token()? {
                Token::Semicolon if !first => return Ok(()),
                Token::Word(name) => name,
                other => return Err(self.expected("the name of a property", other)),
            };
            if name == "END" || words.contains(&name) || counted.iter().any(|(word, _)| *word == name) {
                return Err(self.invalid(format_args!("{name} is a statement and not the name of a property. A semicolon may be missing before it")));
            }
            match self.token()? {
                Token::Word(_) | Token::Text(_) => {}
                other => return Err(self.expected(&format!("the value of property {}", shown(name)), other)),
            }
            if name.starts_with("LEF57_") || name.starts_with("LEF58_") {
                self.found(Finding::LaterSyntax { property: name, on });
            } else {
                self.not_kept("PROPERTY", Some(on));
            }
            first = false;
        }
    }

    fn read_library(&mut self) -> Result<Vec<AbstractDefinition>> {
        let mut macros = Vec::new();
        let mut names = Names::default();
        loop {
            let word = match self.begin()? {
                Token::Word(word) => word,
                Token::End => {
                    let reason = "the file ends without END LIBRARY, so it may be cut off. If it is complete, add END LIBRARY as its last line";
                    return Err(self.invalid(reason));
                }
                other => return Err(self.expected("a statement", other)),
            };
            match word {
                "END" => {
                    self.keyword("LIBRARY")?;
                    match self.token()? {
                        Token::End => break,
                        _ => return Err(self.invalid("only spaces and comments may follow END LIBRARY. Two files may have been joined")),
                    }
                }
                "MACRO" => {
                    if !self.header.macros_began {
                        self.header.macros_began = true;
                        if self.header.version.is_none() {
                            self.found(Finding::NoVersion);
                        }
                    }
                    macros.push(self.read_macro(&mut names)?);
                }
                "VERSION" | "NAMESCASESENSITIVE" | "BUSBITCHARS" | "DIVIDERCHAR" => self.read_header(word)?,
                "BEGINEXT" => {
                    self.scanner.skip_extension().map_err(|fault| self.fault(fault))?;
                    self.not_kept("BEGINEXT", None);
                }
                _ => {
                    if let Some(&(kind, report, named)) = BLOCKS.iter().find(|(kind, ..)| *kind == word) {
                        self.skip_block(kind, report, named)?;
                    } else if !self.counted(IN_TECHNOLOGY, word, None)? {
                        return Err(self.unknown("the file"));
                    }
                }
            }
        }
        if macros.is_empty() {
            let reason = "the file has no MACRO, so there is no cell to import. Technology is not read from LEF: it comes from the PDK package";
            return Err(Refusal::unsupported(WHAT, reason));
        }
        Ok(macros)
    }

    fn read_header(&mut self, word: &str) -> Result<()> {
        if self.header.macros_began {
            return Err(self.invalid("it has to come before the first MACRO, because it says how names are read"));
        }
        let mut header = std::mem::take(&mut self.header);
        match word {
            "VERSION" => {
                let version = self.word("a version")?;
                let minor = version.strip_prefix("5.").and_then(|minor| minor.parse::<u8>().ok()).filter(|minor| (3..=8).contains(minor));
                let minor = minor.filter(|_| version.len() == 3);
                let Some(minor) = minor else {
                    return Err(self.unsupported(format_args!("version {} is not one of 5.3 to 5.8", shown(version))));
                };
                self.set(&mut header.version, minor, "file")?;
            }
            "NAMESCASESENSITIVE" => {
                let sensitive = match self.word("ON or OFF")? {
                    "ON" => true,
                    "OFF" => false,
                    other => return Err(self.expected("ON or OFF", Token::Word(other))),
                };
                self.set(&mut header.case_sensitive, sensitive, "file")?;
                if !sensitive {
                    self.not_kept("NAMESCASESENSITIVE OFF", None);
                }
            }
            "BUSBITCHARS" => {
                let characters = self.characters::<2>("a string of two different characters, such as \"[]\"")?;
                if characters[0] == characters[1] {
                    return Err(self.invalid("the two characters are the same"));
                }
                self.set(&mut header.bus_characters, characters, "file")?;
                if &characters != b"[]" {
                    self.not_kept("BUSBITCHARS", None);
                }
            }
            _ => {
                let [divider] = self.characters::<1>("a string of one character, such as \"/\"")?;
                self.set(&mut header.divider, divider, "file")?;
                if divider != b'/' {
                    self.not_kept("DIVIDERCHAR", None);
                }
            }
        }
        self.semicolon()?;
        self.header = header;
        Ok(())
    }

    /// A string of exactly `N` printable characters.
    fn characters<const N: usize>(&mut self, wanted: &str) -> Result<[u8; N]> {
        let token = self.token()?;
        let characters = match token {
            Token::Text(text) if text.iter().all(u8::is_ascii_graphic) => <[u8; N]>::try_from(text).ok(),
            _ => None,
        };
        characters.ok_or_else(|| self.expected(wanted, token))
    }

    /// Skip a block of the technology part, statement by statement, to its `END`.
    fn skip_block(&mut self, kind: &'static str, report: &'static str, named: bool) -> Result<()> {
        let start = self.place;
        // How the block ends, and the block inside it that is open. Only NONDEFAULTRULE has blocks inside, and
        // these have none.
        let end = if named { self.name("a name")? } else { kind };
        let mut inner: Option<&str> = None;
        loop {
            let word = self.statement(kind)?;
            match word {
                "END" => {
                    self.end_of(inner.unwrap_or(end))?;
                    if inner.take().is_none() {
                        break;
                    }
                    continue;
                }
                "MACRO" if kind != "PROPERTYDEFINITIONS" => {
                    let reason = format!("a MACRO inside the {kind} that starts at line {}, whose END may be missing", start.line);
                    return Err(self.invalid(reason));
                }
                "LAYER" | "VIA" | "SPACING" if kind == "NONDEFAULTRULE" && inner.is_none() => {
                    inner = Some(if word == "SPACING" { word } else { self.name("a name")? });
                    continue;
                }
                "BEGINEXT" => return Err(self.unsupported("an extension is only read outside other blocks")),
                _ => {}
            }
            loop {
                match self.token()? {
                    Token::Semicolon => break,
                    Token::End => return Err(self.expected("\";\"", Token::End)),
                    Token::Word(word @ ("END" | "BEGINEXT")) => {
                        return Err(self.invalid(format_args!("{word} inside a statement, so a semicolon may be missing before it")));
                    }
                    Token::Word(_) | Token::Text(_) => {}
                }
            }
        }
        self.place = start;
        self.not_kept(report, None);
        Ok(())
    }

    /// Read the name after an `END`.
    fn end_of(&mut self, name: &str) -> Result<()> {
        match self.token()? {
            Token::Word(word) if word == name => Ok(()),
            other => Err(self.expected(&format!("{} after it", shown(name)), other)),
        }
    }

    fn count_name(&mut self, name: &str) -> Result<()> {
        self.budget.name(name).map_err(|reason| self.unsupported(reason))
    }

    /// Add a name that has to be the only one of its kind.
    fn distinct(&self, names: &mut Names<'a>, name: &'a str, what: &str) -> Result<()> {
        match names.add(name, self.header.may_ignore_case()) {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.invalid(format_args!("a second {what} named {}", shown(name)))),
            Err(other) => Err(self.may_be_one(what, name, other)),
        }
    }

    fn may_be_one(&self, what: &str, name: &str, other: &str) -> Refusal {
        self.unsupported(format_args!(
            "{what} names {} and {} differ only in case, and in this file they may be the same name. NAMESCASESENSITIVE ON or a \
             VERSION from 5.6 says that they are not",
            shown(other),
            shown(name)
        ))
    }

    fn read_macro(&mut self, names: &mut Names<'a>) -> Result<AbstractDefinition> {
        const BLOCK: &str = "MACRO";
        let name = self.name("a name")?;
        self.count_name(name)?;
        self.distinct(names, name, "macro")?;
        let start = Place { cell: Some(name), ..self.place };
        self.place = start;
        let mut parts = Macro::default();
        let mut pin_names = Names::default();
        let mut has_density = None;
        loop {
            match self.statement(BLOCK)? {
                "END" => {
                    self.end_of(name)?;
                    break;
                }
                "CLASS" => {
                    let class = self.one_of(CLASSES)?;
                    self.set(&mut parts.class, class, BLOCK)?;
                }
                "SIZE" => {
                    let width = self.length()?;
                    self.keyword("BY")?;
                    let size = Point { x: width, y: self.length()? };
                    self.semicolon()?;
                    if size.x <= 0 || size.y <= 0 {
                        return Err(self.invalid("both numbers have to be more than 0"));
                    }
                    self.set(&mut parts.size, size, BLOCK)?;
                }
                "ORIGIN" => {
                    let origin = self.point()?;
                    self.semicolon()?;
                    self.set(&mut parts.origin, origin, BLOCK)?;
                }
                "FOREIGN" => {
                    let foreign = self.read_foreign()?;
                    if parts.foreign.is_some() {
                        return Err(self.unsupported("a second one in one MACRO, and the design holds the coordinates of one structure"));
                    }
                    parts.foreign = Some(foreign);
                }
                "SYMMETRY" => {
                    let symmetry = self.read_symmetry()?;
                    self.set(&mut parts.symmetry, symmetry, BLOCK)?;
                }
                "SITE" => {
                    let site = self.name("a name")?;
                    match self.token()? {
                        Token::Semicolon => {}
                        Token::Word(word) if is_number(word) => {
                            return Err(self.unsupported("a pattern of sites, which the design has no place for"));
                        }
                        other => return Err(self.expected("\";\"", other)),
                    }
                    self.count_name(site)?;
                    parts.sites.push(site.to_owned());
                }
                "PIN" => {
                    let pin = self.read_pin(&mut pin_names)?;
                    parts.pins.push(pin);
                }
                "OBS" => {
                    let mut pen = None;
                    loop {
                        match self.statement("OBS")? {
                            "END" => break,
                            word => {
                                if !self.read_geometry(word, "OBS", &mut pen, &mut parts.obstructions)? {
                                    return Err(self.unknown("an OBS"));
                                }
                            }
                        }
                    }
                }
                "DENSITY" => {
                    self.set(&mut has_density, (), BLOCK)?;
                    self.skip_density()?;
                }
                "PROPERTY" => self.property(BLOCK, MACRO_WORDS, COUNTED_ON_MACRO)?,
                word => {
                    if !self.counted(COUNTED_ON_MACRO, word, Some(BLOCK))? {
                        return Err(self.unknown("a MACRO"));
                    }
                }
            }
        }
        self.place = Place { statement: "", ..start };
        let definition = self.finish_macro(name, parts)?;
        self.place = Place::default();
        Ok(definition)
    }

    fn read_foreign(&mut self) -> Result<Foreign<'a>> {
        let line = self.place.line;
        let name = self.name("a name")?;
        self.budget.name_bytes(name).map_err(|reason| self.unsupported(reason))?;
        let x = match self.token()? {
            Token::Semicolon => return Ok(Foreign { name, at: None, line }),
            Token::Word(word) => self.to_nanometres(word)?,
            other => return Err(self.expected("a point or \";\"", other)),
        };
        let at = Some(Point { x, y: self.length()? });
        match self.token()? {
            Token::Semicolon => return Ok(Foreign { name, at, line }),
            Token::Word("N") => {}
            Token::Word(turned @ ("W" | "S" | "E" | "FN" | "FW" | "FS" | "FE")) => {
                return Err(self.unsupported(format_args!("orientation {turned}: the abstract would have other coordinates than the layout")));
            }
            other => return Err(self.expected("an orientation or \";\"", other)),
        }
        self.semicolon()?;
        Ok(Foreign { name, at, line })
    }

    fn read_symmetry(&mut self) -> Result<Symmetry> {
        let mut symmetry = Symmetry::default();
        loop {
            match self.token()? {
                Token::Word("X") => symmetry.x = true,
                Token::Word("Y") => symmetry.y = true,
                Token::Word("R90") => symmetry.r90 = true,
                Token::Semicolon if symmetry != Symmetry::default() => return Ok(symmetry),
                other => return Err(self.expected("X, Y or R90", other)),
            }
        }
    }

    /// Read past a `DENSITY` block: rectangles with a density, on layers.
    fn skip_density(&mut self) -> Result<()> {
        const NUMBERS: &[Part] = &[Part::Number; 5];
        let start = self.place;
        let mut has_layer = false;
        loop {
            match self.statement("DENSITY")? {
                "END" => break,
                "LAYER" => {
                    self.form(&[Part::Name])?;
                    has_layer = true;
                }
                "RECT" if has_layer => self.form(NUMBERS)?,
                _ => return Err(self.unknown("a DENSITY")),
            }
        }
        self.place = start;
        self.not_kept("DENSITY", Some("MACRO"));
        Ok(())
    }

    fn read_pin(&mut self, names: &mut Names<'a>) -> Result<Pin<'a>> {
        const BLOCK: &str = "PIN";
        let name = self.name("a name")?;
        self.count_name(name)?;
        self.distinct(names, name, "pin")?;
        if let Some(characters) = self.header.bus_characters.filter(|characters| characters != b"[]")
            && name.bytes().any(|byte| characters.contains(&byte) || matches!(byte, b'[' | b']'))
        {
            return Err(self.unsupported(format_args!(
                "the pin name {} has bus characters in it. The file sets them to {:?} and an export to \"[]\", so other pins would be bits of a bus",
                shown(name),
                characters.map(char::from).iter().collect::<String>()
            )));
        }
        let start = Place { pin: Some(name), ..self.place };
        self.place = start;
        let (mut direction, mut usage, mut shape) = (None, None, None);
        let mut ports = Vec::new();
        loop {
            match self.statement(BLOCK)? {
                "END" => {
                    self.end_of(name)?;
                    break;
                }
                "DIRECTION" => {
                    let value: PinDirection = self.one_of(DIRECTIONS)?;
                    self.set(&mut direction, value, BLOCK)?;
                }
                "USE" => {
                    let value: PinUse = self.one_of(USES)?;
                    self.set(&mut usage, value, BLOCK)?;
                }
                "SHAPE" => {
                    let value: PinShape = self.one_of(SHAPES)?;
                    self.set(&mut shape, value, BLOCK)?;
                }
                "PORT" => ports.extend(self.read_port()?),
                "PROPERTY" => self.property(BLOCK, PIN_WORDS, COUNTED_ON_PIN)?,
                word => {
                    if !self.counted(COUNTED_ON_PIN, word, Some(BLOCK))? {
                        return Err(self.unknown("a PIN"));
                    }
                }
            }
        }
        self.place = start;
        if direction.is_none() {
            self.found(Finding::NoDirection);
        }
        if ports.is_empty() {
            self.found(Finding::NoGeometry);
        }
        self.place.pin = None;
        let attributes = PinAttributes { direction: direction.unwrap_or(PinDirection::Input), usage: usage.unwrap_or(PinUse::Signal), shape };
        Ok(Pin { name, attributes, ports })
    }

    /// The shapes of a `PORT`, if any of them are kept.
    fn read_port(&mut self) -> Result<Option<Drawn>> {
        let start = self.place;
        let (mut pen, mut drawn, mut empty, mut class) = (None, Drawn::default(), true, None);
        loop {
            match self.statement("PORT")? {
                "END" => break,
                word => {
                    if self.read_geometry(word, "PIN", &mut pen, &mut drawn)? {
                        empty &= matches!(word, "LAYER" | "WIDTH");
                    } else if self.counted(COUNTED_ON_PORT, word, Some("PORT"))? {
                        self.set(&mut class, (), "PORT")?;
                    } else {
                        return Err(self.unknown("a PORT"));
                    }
                }
            }
        }
        if empty {
            self.place = start;
            self.not_kept("PORT without geometry", None);
        }
        // Many pins have one shape in each PORT, and a list starts with room for more.
        drawn.shapes.shrink_to_fit();
        drawn.lines.shrink_to_fit();
        Ok(Some(drawn).filter(|drawn| !drawn.shapes.is_empty()))
    }

    /// Read a statement of a `PORT` or `OBS` if it is about geometry.
    fn read_geometry(&mut self, word: &str, on: &'static str, pen: &mut Option<Pen<'a>>, drawn: &mut Drawn) -> Result<bool> {
        match word {
            "LAYER" => *pen = Some(self.read_layer()?),
            "WIDTH" => {
                let Some(pen) = pen else {
                    return Err(self.invalid("there is no LAYER before it in this block"));
                };
                let width = self.length()?;
                self.semicolon()?;
                if width <= 0 {
                    return Err(self.invalid("the width has to be more than 0"));
                }
                pen.width = Some(width);
            }
            "RECT" | "PATH" | "POLYGON" => {
                let Some(pen) = pen else {
                    return Err(self.invalid("there is no LAYER before it in this block"));
                };
                self.read_shape(word, on, *pen, drawn)?;
            }
            "VIA" => {
                return Err(
                    self.unsupported("a placed via: its shapes are in a VIA definition, which is technology, so its metal and cuts would be missing")
                );
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn read_layer(&mut self) -> Result<Pen<'a>> {
        let layer = self.name("a layer name")?;
        match self.token()? {
            Token::Semicolon => {}
            Token::Word(word @ ("EXCEPTPGNET" | "SPACING" | "DESIGNRULEWIDTH")) => {
                return Err(self.unsupported(format_args!("{word} changes what the shapes block, and the design has no place for it")));
            }
            other => return Err(self.expected("\";\"", other)),
        }
        let target = match self.layers.get(layer) {
            Some(LefLayer::Native(native)) => Target::Keep(*native),
            Some(LefLayer::LeaveOut) => Target::LeaveOut,
            None => Target::Unmapped,
        };
        if target == Target::Unmapped {
            let known = self.unmapped.iter().any(|(name, _)| *name == layer);
            // One more than are listed shows that there are more.
            if !known && self.unmapped.len() <= LISTED_LAYERS {
                self.unmapped.push((layer, self.place.line));
            }
        } else {
            if let Err(other) = self.used_layers.add(layer, self.header.may_ignore_case()) {
                return Err(self.may_be_one("layer", layer, other));
            }
            if let Target::Keep(native) = target {
                let other = *self.natives.entry(native).or_insert(layer);
                if other != layer {
                    return Err(self.invalid(format_args!("layers {} and {} both map to native layer {}", shown(other), shown(layer), native.0)));
                }
            }
        }
        Ok(Pen { layer, target, width: None })
    }

    fn read_shape(&mut self, word: &str, on: &'static str, pen: Pen<'a>, drawn: &mut Drawn) -> Result<()> {
        let mut token = self.token()?;
        if token == Token::Word("MASK") {
            return Err(self.unsupported("a MASK number: the design has no mask colours"));
        }
        let iterated = token == Token::Word("ITERATE");
        if iterated {
            token = self.token()?;
        }
        self.points.clear();
        // The points end at the semicolon, or at the pattern of an ITERATE.
        let last = if iterated { Token::Word("DO") } else { Token::Semicolon };
        while token != last {
            let Token::Word(x) = token else {
                return Err(self.expected(if iterated { "a number or DO" } else { "a number or \";\"" }, token));
            };
            let point = Point { x: self.to_nanometres(x)?, y: self.length()? };
            if self.points.len() == MAX_POINTS {
                return Err(self.unsupported(format_args!("more than {MAX_POINTS} points, which is the limit for one shape")));
            }
            self.points.push(point);
            token = self.token()?;
        }
        let pattern = if iterated { Some(self.read_pattern()?) } else { None };

        let (pieces, cleaned, split) = match word {
            "RECT" => (vec![self.rectangle()?], false, false),
            "PATH" => (vec![self.wire(pen.width)?], false, false),
            _ => {
                let covered = covered(&self.points).map_err(|reason| self.unsupported(reason))?;
                (covered.pieces, covered.cleaned, covered.split)
            }
        };
        self.budget.shapes(&pieces, pattern.map(|pattern| pattern.copies())).map_err(|reason| self.unsupported(reason))?;

        let kept = match pen.target {
            Target::Keep(native) => Some(native),
            Target::LeaveOut => {
                self.found(Finding::LeftOut { layer: pen.layer, on });
                None
            }
            Target::Unmapped => None,
        };
        if kept.is_some() {
            for (happened, finding) in [(cleaned, Finding::Cleaned), (split, Finding::Split), (pattern.is_some(), Finding::Copied)] {
                if happened {
                    self.found(finding);
                }
            }
        }
        let line = self.place.line;
        let mut keep = |geometry| {
            if let Some(native) = kept {
                drawn.shapes.push((native, geometry));
                drawn.lines.push(line);
            }
        };
        let Some(Pattern { columns, rows, step }) = pattern else {
            pieces.into_iter().for_each(keep);
            return Ok(());
        };
        for row in 0..rows {
            for column in 0..columns {
                let by = [i128::from(column) * i128::from(step.x), i128::from(row) * i128::from(step.y)];
                for piece in &pieces {
                    let mut copy = piece.clone();
                    shift(&mut copy, by).ok_or_else(|| self.unsupported("a copy lies outside the coordinate range"))?;
                    keep(copy);
                }
            }
        }
        Ok(())
    }

    fn count(&mut self) -> Result<u32> {
        let word = self.word("a count")?;
        let digits = word.bytes().all(|byte| byte.is_ascii_digit());
        let count = word.parse::<u32>().ok().filter(|&count| digits && count > 0);
        count.ok_or_else(|| self.invalid(format_args!("{} is not a count from 1 to {}", shown(word), u32::MAX)))
    }

    /// Read `DO nx BY ny STEP dx dy ;` after its first word.
    fn read_pattern(&mut self) -> Result<Pattern> {
        let columns = self.count()?;
        self.keyword("BY")?;
        let rows = self.count()?;
        self.keyword("STEP")?;
        let step = self.point()?;
        self.semicolon()?;
        if (columns > 1 && step.x == 0) || (rows > 1 && step.y == 0) {
            return Err(self.invalid("a step of 0 puts several copies on each other"));
        }
        Ok(Pattern { columns, rows, step })
    }

    fn rectangle(&self) -> Result<Geometry> {
        let &[a, b] = self.points.as_slice() else {
            return Err(self.invalid(format_args!("a rectangle has two corners, and this has {} points", self.points.len())));
        };
        if a.x == b.x || a.y == b.y {
            return Err(self.invalid("the rectangle has no area"));
        }
        Ok(Geometry::Rect(Rect::from_corners(a, b)))
    }

    fn wire(&self, width: Option<i64>) -> Result<Geometry> {
        let Some(width) = width else {
            return Err(self.unsupported("there is no WIDTH after the last LAYER, and the default width of the layer is technology"));
        };
        if self.points.len() < 2 {
            return Err(self.unsupported("a wire needs two points"));
        }
        if !self.points.windows(2).all(|pair| is_segment(pair[0], pair[1])) {
            return Err(self.invalid("a segment that is sloped or has no length"));
        }
        Ok(Geometry::Path(Path { points: self.points.clone(), width, end: PathEnd::HalfWidth }))
    }

    /// Put the parts of a macro together, in the coordinates that [`read_lef`] describes.
    fn finish_macro(&mut self, name: &'a str, parts: Macro<'a>) -> Result<AbstractDefinition> {
        let Some(size) = parts.size else {
            return Err(self.invalid("the MACRO has no SIZE"));
        };
        let wide = |point: Point| [i128::from(point.x), i128::from(point.y)];
        let origin = wide(parts.origin.unwrap_or_default());
        let at = match &parts.foreign {
            Some(Foreign { at: Some(at), .. }) => Some(wide(*at)),
            Some(Foreign { at: None, .. }) if origin == [0, 0] => Some([0, 0]),
            _ => None,
        };
        let foreign = match parts.foreign {
            Some(foreign) if at.is_some() => Some(foreign.name.to_owned()),
            Some(foreign) => {
                let start = self.place;
                self.place.line = foreign.line;
                self.not_kept("FOREIGN without a point beside an ORIGIN that is not 0 0", Some("MACRO"));
                self.place = start;
                None
            }
            None => None,
        };
        let (by, corner) = match at {
            Some(at) => ([origin[0] + at[0], origin[1] + at[1]], at),
            None => ([0, 0], origin.map(|value| -value)),
        };
        let point = |x: i128, y: i128| Some(Point { x: i64::try_from(x).ok()?, y: i64::try_from(y).ok()? });
        let outline = point(corner[0], corner[1]).zip(point(corner[0] + i128::from(size.x), corner[1] + i128::from(size.y)));
        let Some((min, max)) = outline else {
            return Err(self.unsupported("the area that SIZE gives does not fit the coordinate range, after ORIGIN and FOREIGN"));
        };

        let mut pins = Vec::with_capacity(parts.pins.len());
        for pin in parts.pins {
            self.place.pin = Some(pin.name);
            let ports = pin.ports.into_iter().map(|port| self.moved(port, by)).collect::<Result<_>>()?;
            pins.push(PinDefinition { name: pin.name.to_owned(), attributes: pin.attributes, ports });
        }
        self.place.pin = None;
        Ok(AbstractDefinition {
            name: name.to_owned(),
            outline: Rect { min, max },
            foreign,
            class: parts.class,
            symmetry: parts.symmetry.unwrap_or_default(),
            sites: parts.sites,
            pins,
            obstructions: self.moved(parts.obstructions, by)?,
        })
    }

    fn moved(&mut self, mut drawn: Drawn, by: [i128; 2]) -> Result<Vec<(LayerId, Geometry)>> {
        if by != [0, 0] {
            for ((_, geometry), &line) in drawn.shapes.iter_mut().zip(&drawn.lines) {
                if shift(geometry, by).is_none() {
                    self.place.line = line;
                    return Err(self.unsupported("the shape does not fit the coordinate range, after ORIGIN and FOREIGN move it"));
                }
            }
        }
        Ok(drawn.shapes)
    }

    /// Refuse the file if it uses layers that the map does not have, all of them at once.
    fn check_mapped(&self) -> Result<()> {
        if self.unmapped.is_empty() {
            return Ok(());
        }
        let listed: Vec<_> = self.unmapped.iter().take(LISTED_LAYERS).map(|(name, line)| format!("{} (line {line})", shown(name))).collect();
        let more = if self.unmapped.len() > LISTED_LAYERS { " and more" } else { "" };
        let reason = format!("layers without a mapping: {}{more}. Map each of them to a native layer, or leave it out by name", listed.join(", "));
        Err(Refusal::invalid(WHAT, reason))
    }
}

/// The copies of an `ITERATE` statement.
#[derive(Clone, Copy)]
struct Pattern {
    columns: u32,
    rows: u32,
    step: Point,
}

impl Pattern {
    fn copies(self) -> u128 {
        u128::from(self.columns) * u128::from(self.rows)
    }
}

/// Move a shape, or `None` if it leaves the coordinate range. The shape is then not usable.
fn shift(geometry: &mut Geometry, [dx, dy]: [i128; 2]) -> Option<()> {
    let shift = |point: &mut Point| {
        *point = Point { x: i64::try_from(i128::from(point.x) + dx).ok()?, y: i64::try_from(i128::from(point.y) + dy).ok()? };
        Some(())
    };
    match geometry {
        Geometry::Rect(rect) => shift(&mut rect.min).and_then(|()| shift(&mut rect.max)),
        Geometry::Polygon(polygon) => polygon.points.iter_mut().try_for_each(shift),
        Geometry::Path(path) => path.points.iter_mut().try_for_each(shift),
        Geometry::Label { at, .. } => shift(at),
    }
}

fn is_oxide(word: &str) -> bool {
    word.strip_prefix("OXIDE")
        .and_then(|number| number.parse::<u8>().ok().filter(|_| !number.starts_with(['0', '+'])))
        .is_some_and(|number| number <= 32)
}

/// Words as `A, B or C`.
fn listing(words: impl Iterator<Item = &'static str>) -> String {
    let mut words: Vec<_> = words.collect();
    match words.pop() {
        Some(last) if !words.is_empty() => format!("{} or {last}", words.join(", ")),
        last => last.unwrap_or_default().to_owned(),
    }
}

#[cfg(test)]
mod tests;
