//! Random abstracts, written by the exporter and by a printer of its own, and read back.

use proptest::prelude::*;

use super::*;

/// Every name differs from the others in more than its case.
fn names(count: std::ops::Range<usize>) -> impl Strategy<Value = Vec<String>> {
    let name = prop_oneof![4 => "[A-Z][A-Z0-9_]{0,6}", 1 => "[-+!$%&'()*,./:<=>?@\\[\\\\^_`{|}~a-zA-Z0-9]{0,6}[a-zA-Z0-9\\]]"];
    prop::collection::vec(name.prop_filter("a name", |name| is_name(name)), count).prop_map(|mut names| {
        let mut seen = BTreeSet::new();
        names.retain(|name| seen.insert(name.to_ascii_lowercase()));
        names
    })
}

/// Coordinates up to `range`. Small ones make contacts likely.
fn position(range: i64) -> impl Strategy<Value = Point> {
    let axis = move || prop_oneof![-20i64..20, -range..=range];
    (axis(), axis()).prop_map(|(x, y)| Point { x, y })
}

/// Steps up from a straight base, or a rectangle with its corners cut off at 45 degrees.
fn ring(range: i64) -> impl Strategy<Value = Geometry> {
    let steps = prop::collection::vec((1i64..30, 1i64..30), 1..8).prop_map(|steps| {
        let width: i64 = steps.iter().map(|step| step.0).sum();
        let (mut ring, mut x) = (vec![(0, 0), (width, 0)], width);
        for (step, height) in steps {
            ring.push((x, height));
            x -= step;
            ring.push((x, height));
        }
        ring
    });
    let cut = (20i64..60, 20i64..60, prop::array::uniform4(0i64..10))
        .prop_map(|(w, h, [a, b, c, d])| vec![(a, 0), (w - b, 0), (w, b), (w, h - c), (w - c, h), (d, h), (0, h - d), (0, a)]);
    let range = range.min(1 << 40);
    (prop_oneof![steps, cut], -range / 2..=range / 2, -range / 2..=range / 2, any::<prop::sample::Index>()).prop_map(|(mut ring, dx, dy, first)| {
        ring.dedup();
        if ring.first() == ring.last() {
            ring.pop();
        }
        let first = first.index(ring.len());
        ring.rotate_left(first);
        Geometry::Polygon(Polygon { points: ring.into_iter().map(|(x, y)| Point { x: x + dx, y: y + dy }).collect() })
    })
}

fn path(range: i64) -> impl Strategy<Value = Geometry> {
    let step = || prop_oneof![(1i64..50).prop_map(|step| Some((step, 0))), Just(None)];
    let turns = prop::collection::vec((any::<bool>(), any::<bool>(), step()), 1..8);
    (position(range / 2), turns, prop_oneof![1i64..500, 1..=range]).prop_map(move |(start, turns, width)| {
        let mut points = vec![start];
        let mut at = start;
        for (across, back, step) in turns {
            let step = step.map_or(range / 20 + 1, |(step, _)| step) * if back { -1 } else { 1 };
            if across {
                at.x += step;
            } else {
                at.y += step;
            }
            points.push(at);
        }
        Geometry::Path(Path { points, width, end: PathEnd::HalfWidth })
    })
}

fn shape(range: i64) -> impl Strategy<Value = (LayerId, Geometry)> {
    let corners = (position(range), position(range)).prop_filter("a rectangle with area", |(a, b)| a.x != b.x && a.y != b.y);
    let rect = corners.prop_map(|(a, b)| Geometry::Rect(Rect::from_corners(a, b)));
    (prop::sample::select(vec![M1, M2, V1]), prop_oneof![2 => rect, 1 => ring(range), 1 => path(range)])
}

fn attributes() -> impl Strategy<Value = PinAttributes> {
    fn any_of<T: Copy + std::fmt::Debug + 'static>(table: &'static [(T, &'static str)]) -> impl Strategy<Value = T> {
        (0..table.len()).prop_map(|index| table[index].0)
    }
    (any_of(DIRECTIONS), any_of(USES), prop::option::of(any_of(SHAPES))).prop_map(|(direction, usage, shape)| PinAttributes {
        direction,
        usage,
        shape,
    })
}

fn definition(range: i64) -> impl Strategy<Value = AbstractDefinition> {
    let size = move || prop_oneof![1i64..100, 1..=range];
    let outline = (position(range), size(), size()).prop_map(|(min, w, h)| area(min.x, min.y, min.x + w, min.y + h));
    let class = prop::option::of((0..CLASSES.len()).prop_map(|index| CLASSES[index].0));
    let symmetry = any::<[bool; 3]>().prop_map(|[x, y, r90]| Symmetry { x, y, r90 });
    let foreign = names(0..2).prop_map(|names| names.into_iter().next());
    let port = || prop::collection::vec(shape(range), 1..4);
    let content = (attributes(), prop::collection::vec(port(), 0..3));
    let pins = (names(0..5), prop::collection::vec(content, 5)).prop_map(|(names, contents)| {
        let pin = |(name, (attributes, ports))| PinDefinition { name, attributes, ports };
        names.into_iter().zip(contents).map(pin).collect()
    });
    let blocked = prop::collection::vec(shape(range), 0..5);
    (outline, foreign, class, symmetry, names(0..3), pins, blocked).prop_map(|(outline, foreign, class, symmetry, sites, pins, obstructions)| {
        AbstractDefinition { name: String::new(), outline, foreign, class, symmetry, sites, pins, obstructions }
    })
}

fn definitions(range: i64) -> impl Strategy<Value = Vec<AbstractDefinition>> {
    (names(1..4), prop::collection::vec(definition(range), 3)).prop_map(|(names, definitions)| {
        names.into_iter().zip(definitions).map(|(name, definition)| AbstractDefinition { name, ..definition }).collect()
    })
}

/// Prints abstracts in every way that the format allows, by the choices in `dice`.
struct Printer {
    dice: Vec<u8>,
    next: usize,
    text: String,
    /// What the coordinates in the file are less than those of the definition.
    shift: Point,
}

impl Printer {
    fn roll(&mut self, sides: u8) -> u8 {
        self.next += 1;
        self.dice[self.next % self.dice.len()] % sides
    }

    fn word(&mut self, word: &str) {
        self.text.push_str(word);
        let space = [" ", " ", " ", "\t", "\n", "\r\n", "  ", " # END ;\n", "\n#\"\n"][usize::from(self.roll(9))];
        self.text.push_str(space);
    }

    fn words(&mut self, words: &str) {
        words.split(' ').for_each(|word| self.word(word));
    }

    /// A semicolon, often without a space before it.
    fn done(&mut self) {
        if self.roll(2) == 0 {
            self.text.truncate(self.text.trim_end().len());
            // A comment would hide it.
            if self.text.lines().last().is_some_and(|line| line.contains('#')) {
                self.text.push('\n');
            }
        }
        self.word(";");
    }

    /// Nanometres in one of the spellings of a number of micrometres.
    fn number(&mut self, value: i64) {
        let (sign, size) = (if value < 0 { "-" } else { ["", "", "+"][usize::from(self.roll(3))] }, value.unsigned_abs());
        let (whole, rest) = (size / 1000, size % 1000);
        let digits = match self.roll(5) {
            0 => format!("{size}e-3"),
            1 => format!("{whole}.{rest:03}000"),
            2 => format!("00{size}000.E-6"),
            3 if rest == 0 => format!("{whole}"),
            4 if whole == 0 => format!(".{rest:03}"),
            _ => format!("{whole}.{rest:03}"),
        };
        self.word(&format!("{sign}{digits}"));
    }

    fn point(&mut self, point: Point) {
        self.number(point.x);
        self.number(point.y);
    }

    fn coordinates(&mut self, point: Point) {
        self.point(Point { x: point.x - self.shift.x, y: point.y - self.shift.y });
    }

    fn shapes(&mut self, shapes: &[(LayerId, Geometry)]) {
        let (mut layer, mut width) = (None, None);
        for (native, geometry) in shapes {
            if layer != Some(native) || self.roll(4) == 0 {
                self.words(["LAYER M1", "LAYER M2", "LAYER V1"][native.0 as usize - 11]);
                self.done();
                (layer, width) = (Some(native), None);
            }
            match geometry {
                Geometry::Rect(Rect { min, max }) => {
                    let (a, b) = (Point { x: min.x, y: max.y }, Point { x: max.x, y: min.y });
                    let (first, second) = [(*min, *max), (*max, *min), (a, b), (b, a)][usize::from(self.roll(4))];
                    self.word("RECT");
                    self.coordinates(first);
                    self.coordinates(second);
                }
                Geometry::Polygon(polygon) => {
                    self.word("POLYGON");
                    let mut points = polygon.points.clone();
                    if self.roll(2) == 0 {
                        points[1..].reverse();
                    }
                    points.into_iter().for_each(|point| self.coordinates(point));
                }
                Geometry::Path(path) => {
                    if width != Some(path.width) || self.roll(4) == 0 {
                        self.word("WIDTH");
                        self.number(path.width);
                        self.done();
                        width = Some(path.width);
                    }
                    self.word("PATH");
                    path.points.iter().for_each(|&point| self.coordinates(point));
                }
                Geometry::Label { .. } => {}
            }
            self.done();
        }
    }

    fn pin(&mut self, pin: &PinDefinition) {
        self.words(&format!("PIN {}", pin.name));
        let PinAttributes { direction, usage, shape } = pin.attributes;
        let mut statements = vec![format!("DIRECTION {}", words_of(DIRECTIONS, direction))];
        if usage != PinUse::Signal || self.roll(2) == 0 {
            statements.push(format!("USE {}", words_of(USES, usage)));
        }
        statements.extend(shape.map(|shape| format!("SHAPE {}", words_of(SHAPES, shape))));
        let early = usize::from(self.roll(4)).min(pin.ports.len());
        for port in &pin.ports[..early] {
            self.port(port);
        }
        while !statements.is_empty() {
            let index = usize::from(self.roll(3)) % statements.len();
            let statement = statements.remove(index);
            self.words(&statement);
            self.done();
        }
        for port in &pin.ports[early..] {
            self.port(port);
        }
        self.words(&format!("END {}", pin.name));
    }

    fn port(&mut self, shapes: &[(LayerId, Geometry)]) {
        self.word("PORT");
        self.shapes(shapes);
        self.word("END");
    }

    fn print(&mut self, definition: &AbstractDefinition, origin: Point) {
        let AbstractDefinition { name, outline: Rect { min, max }, foreign, class, symmetry, sites, pins, obstructions } = definition;
        // With FOREIGN, any ORIGIN gives the same cell if the coordinates in the file are less by as much. Without
        // it, the coordinates are those of the cell and ORIGIN is the corner of its area.
        let origin = if foreign.is_some() { origin } else { Point { x: -min.x, y: -min.y } };
        self.shift = if foreign.is_some() { Point { x: origin.x + min.x, y: origin.y + min.y } } else { Point::default() };
        self.words(&format!("MACRO {name}"));

        // The statements that can stand anywhere, and those whose order counts.
        let mut anywhere = vec![0, 1];
        anywhere.extend(foreign.as_ref().map(|_| 2));
        anywhere.extend(class.map(|_| 3));
        anywhere.extend((*symmetry != Symmetry::default()).then_some(4));
        let (mut site, mut pin, mut blocked) = (sites.iter(), pins.iter(), obstructions.chunks(2));
        loop {
            let left = [anywhere.len(), site.len(), pin.len(), blocked.len()];
            let kinds: Vec<_> = (0..4).filter(|&kind| left[kind] > 0).collect();
            if kinds.is_empty() {
                break;
            }
            match kinds[usize::from(self.roll(4)) % kinds.len()] {
                0 => {
                    let index = usize::from(self.roll(5)) % anywhere.len();
                    match anywhere.remove(index) {
                        0 => {
                            self.word("SIZE");
                            self.number(max.x - min.x);
                            self.word("BY");
                            self.number(max.y - min.y);
                        }
                        1 if origin == Point::default() && self.roll(2) == 0 => continue,
                        1 => {
                            self.word("ORIGIN");
                            self.point(origin);
                        }
                        2 => {
                            self.words(&format!("FOREIGN {}", foreign.as_deref().unwrap_or_default()));
                            if *min != Point::default() || origin != Point::default() || self.roll(2) == 0 {
                                self.point(*min);
                                if self.roll(2) == 0 {
                                    self.word("N");
                                }
                            }
                        }
                        3 => self.words(&format!("CLASS {}", class.map(|class| words_of(CLASSES, class)).unwrap_or_default())),
                        _ => {
                            self.word("SYMMETRY");
                            for (has, axis) in [(symmetry.r90, "R90"), (symmetry.x, "X"), (symmetry.y, "Y")] {
                                if has {
                                    self.word(axis);
                                }
                            }
                        }
                    }
                    self.done();
                }
                1 => {
                    if let Some(site) = site.next() {
                        self.words(&format!("SITE {site}"));
                        self.done();
                    }
                }
                2 => {
                    if let Some(pin) = pin.next() {
                        self.pin(pin);
                    }
                }
                _ => {
                    if let Some(shapes) = blocked.next() {
                        self.word("OBS");
                        self.shapes(shapes);
                        self.word("END");
                    }
                }
            }
        }
        self.words(&format!("END {name}"));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_written_file_reads_back_equal_and_is_written_again_with_the_same_bytes(
        definitions in prop_oneof![definitions(1_000_000), definitions(i64::MAX / 4)],
    ) {
        let (database, _, options) = stored(&definitions)?;
        let text = encode_lef(&database, &options)?;
        let library = read(&text);
        prop_assert_eq!(&library.macros, &definitions, "{}", String::from_utf8_lossy(&text));
        prop_assert_eq!(library.unsupported, vec![]);
        let bare = definitions.iter().flat_map(|definition| &definition.pins).filter(|pin| pin.ports.is_empty()).count();
        prop_assert_eq!(library.warnings.len(), usize::from(bare > 0), "{:?}", library.warnings);

        // The ids of the second database differ from those of the first.
        let mut again = vec![super::bare("other")];
        again.extend(library.macros);
        let (database, _, mut options) = stored(&again)?;
        options.cells.remove(0);
        prop_assert_eq!(encode_lef(&database, &options)?, text);
    }

    #[test]
    fn every_way_to_write_a_file_gives_the_same_cells(
        definitions in definitions(1_000_000),
        dice in prop::collection::vec(any::<u8>(), 97),
        origin in position(1_000_000),
    ) {
        let mut printer = Printer { dice, next: 0, text: String::new(), shift: Point::default() };
        printer.words("VERSION 5.8");
        printer.done();
        for definition in &definitions {
            printer.print(definition, origin);
        }
        printer.words("END LIBRARY");
        let library = read(&printer.text);
        prop_assert_eq!(&library.macros, &definitions, "{}", printer.text);
        prop_assert_eq!(library.unsupported, vec![]);
    }
}
