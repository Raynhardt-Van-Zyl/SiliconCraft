//! Damaged files: every one is refused, or read as a small reader of its own reads it.

use proptest::prelude::*;

use super::*;

const CELLS: &str = "VERSION 5.8 ;
MACRO NAND
  CLASS CORE ;
  ORIGIN 0.1 0 ;
  SIZE 1.5 BY 2.5 ;
  SITE unit ;
  PIN A
    DIRECTION INPUT ;
    PORT
      LAYER M1 ;
      RECT 0.1 0.2 0.3 0.45 ;
      LAYER M2 ;
      RECT -.5 1 1.125 1.5 ;
    END
  END A
  PIN Z # output
    DIRECTION OUTPUT ;
    ANTENNADIFFAREA 0.25 ;
    PORT
      LAYER M2 ;
      RECT 1 0 1.25 2 ;
    END
    PORT
      LAYER M2 ;
      RECT 1 2 1.5 2.25;
    END
  END Z
  OBS
    LAYER V1 ;
    RECT 0 0 1.5 0.125 ;
    RECT 0 2.375 1.5 2.5 ;
  END
END NAND
MACRO TAP
  SIZE 0.5 BY 2.5 ;
END TAP
END LIBRARY
";

/// Name, corners of the area, and for each pin (or none for `OBS`) and layer the corners of its rectangles.
type Glance = Vec<(String, [f64; 4], Vec<(Option<String>, String, [f64; 4])>)>;

/// Reads a file that has nothing wrong with it, in micrometres. It looks for the few statements that matter,
/// and checks nothing.
fn glance(text: &str) -> Option<Glance> {
    let mut words = Vec::new();
    for line in text.lines() {
        for word in line.split_ascii_whitespace().take_while(|word| !word.starts_with('#')) {
            let bare = word.trim_end_matches(';');
            words.extend(Some(bare).filter(|word| !word.is_empty()));
            words.extend((bare.len() < word.len()).then_some(";"));
        }
    }
    let number = |index: usize| words.get(index).and_then(|word| word.parse::<f64>().ok());
    let rect = |index: usize| {
        let [a, b, c, d] = [number(index)?, number(index + 1)?, number(index + 2)?, number(index + 3)?];
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    };
    let mut macros: Glance = Vec::new();
    let (mut pin, mut layer) = (None, "");
    for (index, &word) in words.iter().enumerate() {
        // Only the first word of a statement counts. A name can look like one.
        let after_name = index > 1 && ["END", "MACRO", "PIN"].contains(&words[index - 2]);
        let starts = index == 0 || words[index - 1] == ";" || ["PORT", "OBS", "END"].contains(&words[index - 1]) || after_name;
        if !starts {
            continue;
        }
        match word {
            "MACRO" => macros.push(((*words.get(index + 1)?).to_owned(), [0.0; 4], vec![])),
            "ORIGIN" => {
                let area = &mut macros.last_mut()?.1;
                (area[0], area[1]) = (-number(index + 1)?, -number(index + 2)?);
            }
            "SIZE" => {
                let area = &mut macros.last_mut()?.1;
                (area[2], area[3]) = (number(index + 1)?, number(index + 3)?);
            }
            "PIN" => pin = Some((*words.get(index + 1)?).to_owned()),
            "OBS" => pin = None,
            "LAYER" => layer = *words.get(index + 1)?,
            "RECT" => macros.last_mut()?.2.push((pin.clone(), layer.to_owned(), rect(index + 1)?)),
            _ => {}
        }
    }
    for (_, area, _) in &mut macros {
        *area = [area[0], area[1], area[0] + area[2], area[1] + area[3]];
    }
    Some(macros)
}

fn seen(definitions: &[AbstractDefinition]) -> Glance {
    let corners = |rect: &Rect| [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|value| value as f64 / 1000.0);
    let names = layer_names();
    definitions
        .iter()
        .map(|definition| {
            let pins = definition.pins.iter().flat_map(|pin| pin.ports.iter().flatten().map(|shape| (Some(pin.name.clone()), shape)));
            let shapes = pins.chain(definition.obstructions.iter().map(|shape| (None, shape)));
            let rects = shapes.filter_map(|(pin, (layer, geometry))| match geometry {
                Geometry::Rect(rect) => Some((pin, names[layer].clone(), corners(rect))),
                _ => None,
            });
            (definition.name.clone(), corners(&definition.outline), rects.collect())
        })
        .collect()
}

/// The same content in the same order, with room for the rounding of the small reader.
fn same(a: &Glance, b: &Glance) -> bool {
    let close = |a: &[f64; 4], b: &[f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-9 * a.abs().max(1.0));
    let close_shape = |a: &(Option<String>, String, [f64; 4]), b: &(Option<String>, String, [f64; 4])| a.0 == b.0 && a.1 == b.1 && close(&a.2, &b.2);
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.0 == b.0 && close(&a.1, &b.1) && a.2.len() == b.2.len() && a.2.iter().zip(&b.2).all(|(a, b)| close_shape(a, b)))
}

#[test]
fn the_small_reader_reads_the_undamaged_file() {
    let library = read(CELLS);
    let [nand, tap] = &library.macros[..] else { panic!("{library:?}") };
    assert_eq!((nand.outline, tap.outline), (area(-100, 0, 1400, 2500), area(0, 0, 500, 2500)));
    assert_eq!(nand.pins[1].ports, [[(M2, rect(1000, 0, 1250, 2000))], [(M2, rect(1000, 2000, 1500, 2250))]]);
    let glance = glance(CELLS).unwrap_or_default();
    assert_eq!(glance[0].2.len(), 6);
    assert!(same(&glance, &seen(&library.macros)), "{glance:?}");
}

#[derive(Debug, Clone)]
enum Damage {
    RemoveWord(prop::sample::Index),
    RepeatWord(prop::sample::Index),
    SwapWords(prop::sample::Index, prop::sample::Index),
    RemoveByte(prop::sample::Index),
    InsertByte(prop::sample::Index, u8),
    ChangeByte(prop::sample::Index, u8),
    RemoveLine(prop::sample::Index),
    RepeatLine(prop::sample::Index),
}

impl Damage {
    fn apply(&self, text: &str) -> String {
        let words: Vec<_> = text.split(' ').collect();
        let lines: Vec<_> = text.split_inclusive('\n').collect();
        let mut bytes = text.as_bytes().to_vec();
        match *self {
            Self::RemoveWord(at) => [&words[..at.index(words.len())], &words[at.index(words.len()) + 1..]].concat().join(" "),
            Self::RepeatWord(at) => [&words[..=at.index(words.len())], &words[at.index(words.len())..]].concat().join(" "),
            Self::SwapWords(a, b) => {
                let mut words = words.clone();
                let (a, b) = (a.index(words.len()), b.index(words.len()));
                words.swap(a, b);
                words.join(" ")
            }
            Self::RemoveLine(at) => [&lines[..at.index(lines.len())], &lines[at.index(lines.len()) + 1..]].concat().concat(),
            Self::RepeatLine(at) => [&lines[..=at.index(lines.len())], &lines[at.index(lines.len())..]].concat().concat(),
            Self::RemoveByte(at) => {
                bytes.remove(at.index(bytes.len()));
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Self::InsertByte(at, byte) => {
                bytes.insert(at.index(bytes.len()), byte);
                String::from_utf8_lossy(&bytes).into_owned()
            }
            Self::ChangeByte(at, byte) => {
                let at = at.index(bytes.len());
                bytes[at] = byte;
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    }
}

fn damage() -> impl Strategy<Value = Damage> {
    let at = any::<prop::sample::Index>;
    let byte = || prop::sample::select(b"0123456789.-+eE ;#\n\"ADMNZ".to_vec());
    prop_oneof![
        at().prop_map(Damage::RemoveWord),
        at().prop_map(Damage::RepeatWord),
        (at(), at()).prop_map(|(a, b)| Damage::SwapWords(a, b)),
        at().prop_map(Damage::RemoveByte),
        (at(), byte()).prop_map(|(at, byte)| Damage::InsertByte(at, byte)),
        (at(), byte()).prop_map(|(at, byte)| Damage::ChangeByte(at, byte)),
        at().prop_map(Damage::RemoveLine),
        at().prop_map(Damage::RepeatLine),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn a_damaged_file_is_refused_or_means_what_it_says(damages in prop::collection::vec(damage(), 1..4)) {
        let text = damages.iter().fold(CELLS.to_owned(), |text, damage| damage.apply(&text));
        if let Ok(library) = read_lef(text.as_bytes(), &layers()) {
            let expected = glance(&text);
            prop_assert!(expected.as_ref().is_some_and(|expected| same(expected, &seen(&library.macros))), "{}\n{:?}\n{:?}", text, expected, library);
        }
    }

    #[test]
    fn any_bytes_are_read_or_refused(bytes in prop::collection::vec(any::<u8>(), 0..200), at in any::<prop::sample::Index>()) {
        let mut text = CELLS.as_bytes().to_vec();
        let at = at.index(text.len());
        let end = (at + bytes.len()).min(text.len());
        text.splice(at..end, bytes.iter().copied());
        for text in [&text[..], &bytes[..]] {
            let _ = read_lef(text, &layers());
        }
    }
}
