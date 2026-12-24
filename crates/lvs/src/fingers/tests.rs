use proptest::prelude::*;
use siliconcraft_netlist::{Dialect, Netlist, parse};

use crate::{
    Check, CompareOptions, FingerCount, Fingers, LvsReport, ParallelTransistors, ParameterRule, Reduction, Result, Side, Source, Verdict, compare,
};

fn netlist(text: &str) -> Netlist {
    parse(&format!("title\n{text}"), Dialect::Ngspice).unwrap()
}

/// Compare two tops with these cards.
fn with(layout: &str, schematic: &str, options: &CompareOptions) -> Result<LvsReport> {
    let circuit = |cards: &str| netlist(&format!(".subckt top d g s b\n{cards}\n.ends"));
    let (layout, schematic) = (circuit(layout), circuit(schematic));
    compare(Source { netlist: &layout, top: "top" }, Source { netlist: &schematic, top: "top" }, options)
}

/// `nch` counts its fingers with `ng`, and equal transistors merge.
fn options() -> CompareOptions {
    CompareOptions {
        finger_counts: vec![FingerCount { model: "NCH".into(), parameter: "Ng".into() }],
        ..merging(ParallelTransistors::AddMultipliers)
    }
}

fn merging(parallel_transistors: ParallelTransistors) -> CompareOptions {
    CompareOptions { reduction: Reduction { parallel_transistors, ..Reduction::default() }, ..CompareOptions::default() }
}

/// One line for each width in nanometres.
fn drawn(widths: &[u64]) -> String {
    widths.iter().enumerate().map(|(at, width)| format!("M{at} d g s b nch w={width}n l=130n\n")).collect()
}

fn ignoring(names: &[&str], options: CompareOptions) -> CompareOptions {
    let parameters = names.iter().map(|name| ParameterRule { element: 'M', parameter: (*name).to_owned(), check: Check::Ignored }).collect();
    CompareOptions { parameters, ..options }
}

#[test]
fn a_transistor_with_the_total_width_is_compared_finger_by_finger() {
    for (schematic, widths, matched) in [
        ("w=1.48u ng=2", &[740, 740][..], true),
        ("w=1.48u ng=2", &[700, 780], false),
        ("w=1.48u ng=2", &[1480], false),
        ("w=1.48u ng=2", &[740], false),
        ("w=1.11u NG=3 m=1", &[370, 370, 370], true),
        ("w=1.48u ng=2 m=2", &[740, 740, 740, 740], true),
        ("w=1.48u ng=2 m=2", &[1480, 1480], false),
        ("w=740n ng=1", &[740], true),
        ("w=740n", &[740], true),
        ("w=740n m=2", &[740, 740], true),
        ("w=1.48u ng=2.0", &[740, 740], true),
    ] {
        let result = with(&drawn(widths), &format!("M1 d g s b nch {schematic} l=130n"), &options()).unwrap();
        assert_eq!(result.matched(), matched, "{schematic} {widths:?}: {:?}", result.verdict);
    }
    // Adding widths takes both, because it forgets the fingers.
    let by_width = CompareOptions { reduction: merging(ParallelTransistors::AddWidths).reduction, ..options() };
    for widths in [&[740, 740][..], &[700, 780], &[1480]] {
        assert!(with(&drawn(widths), "M1 d g s b nch w=1.48u ng=2 l=130n", &by_width).unwrap().matched(), "{widths:?}");
    }
    // Without merging, a transistor with m=2 is not two transistors.
    let apart = CompareOptions { reduction: Reduction::default(), ..options() };
    assert!(!with(&drawn(&[740, 740]), "M1 d g s b nch w=1.48u ng=2 l=130n", &apart).unwrap().matched());
    assert!(with("M1 d g s b nch w=740n l=130n m=2", "M1 d g s b nch w=1.48u ng=2 l=130n", &apart).unwrap().matched());
}

#[test]
fn the_report_names_the_transistors_with_several_fingers() {
    let schematic =
        "M1 d g s b nch w=1.48u l=130n ng=2 m=3\nM2 d g d b nch w=1u l=130n ng=1\nM3 d g d b nch w=1u l=130n\nM4 d g d b pch w=1u l=130n ng=5";
    let report = with(schematic, schematic, &options()).unwrap();
    assert!(report.matched());
    let fingers = |side| Fingers { side, device: "M1".into(), count: 2 };
    assert_eq!(report.fingers, [fingers(Side::Layout), fingers(Side::Schematic)]);
    // A model without the option keeps its `ng`, a parameter like any other.
    let report = with(&drawn(&[740, 740]), "M1 d g s b nch w=1.48u l=130n ng=2", &merging(ParallelTransistors::AddMultipliers)).unwrap();
    let Verdict::Mismatched { mismatches, .. } = &report.verdict else { panic!("{:?}", report.verdict) };
    assert!(mismatches.iter().any(|mismatch| mismatch.to_string().contains("ng is")), "{mismatches:?}");
    assert_eq!(report.fingers, []);
}

#[test]
fn a_number_of_fingers_can_be_an_expression_of_the_hierarchy() {
    let schematic = netlist(
        ".subckt pair d g s b wide=1.48u fingers=2\nM1 d g s b nch w={wide} l=130n ng={fingers}\n.ends\n\
         .subckt top d g s b\nX1 d g s b pair fingers={2*2} wide=2.96u\nX2 d g s b pair\n.ends",
    );
    let layout = netlist(&format!(".subckt top d g s b\n{}.ends", drawn(&[740; 6])));
    let report = compare(Source { netlist: &layout, top: "top" }, Source { netlist: &schematic, top: "top" }, &options()).unwrap();
    assert!(report.matched(), "{:?}", report.verdict);
    let counts: Vec<_> = report.fingers.iter().map(|fingers| (fingers.device.as_str(), fingers.count)).collect();
    assert_eq!(counts, [("M.X1.M1", 4), ("M.X2.M1", 2)]);
}

#[track_caller]
fn refused(schematic: &str, options: &CompareOptions, reason: &str) {
    let text = with(&drawn(&[740]), schematic, options).map(|report| report.verdict).unwrap_err().to_string();
    assert!(text.starts_with("lvs::compare ") && text.contains(reason), "{reason:?} is not in {text}");
}

#[test]
fn a_width_or_count_without_an_exact_answer_is_refused_by_name() {
    let card = |sizes: &str| format!("M7 d g s b nch l=130n {sizes}");
    // The last width has more digits than a number here can have.
    for sizes in ["w=1u ng=3", "w=1e-36 ng=2", "w=1e40 ng=2"] {
        refused(&card(sizes), &options(), "schematic: \"M7\" has ng=");
        refused(&card(sizes), &options(), "is no exact decimal with at most 36 digits and 36 places");
    }
    for count in ["0", "1.5", "-2", "many", "1e18", "1n"] {
        refused(&card(&format!("w=1u ng={count}")), &options(), "but the number of fingers has to be a whole number from 1");
    }
    refused(&card("ng=2"), &options(), "\"M7\" has ng=2 and no w to divide by it");
    refused(&card("w=1u ng=2 m=1e40"), &options(), "an m that is no number or too large");
    refused(&card("w=1u ng=2 m=9e35"), &options(), "an m that is no number or too large");
    // With one finger, a width outside the limits is compared as text, as in any other transistor.
    assert!(with(&card("w=1e40"), &card("w=1e40 ng=1"), &options()).unwrap().matched());
    assert!(!with(&drawn(&[740]), &card("w=1e40 ng=1"), &options()).unwrap().matched());
    // An ignored number of fingers is not read, and neither is an ignored width.
    assert!(!with(&drawn(&[500, 500]), &card("w=1u ng=1.5"), &ignoring(&["ng"], options())).unwrap().matched());
    assert!(with(&drawn(&[1000]), &card("w=1u ng=1.5"), &ignoring(&["ng"], options())).unwrap().matched());
    assert!(with(&drawn(&[1, 2, 3]), &card("w=1u ng=3"), &ignoring(&["w"], options())).unwrap().matched());

    for (counts, reason) in [
        (vec![("nch", "ng"), ("NCH", "nf")], "by two different parameters"),
        (vec![("nch", "M")], "has another meaning for every transistor"),
        (vec![("nch", "ps")], "has another meaning for every transistor"),
    ] {
        let finger_counts = counts.iter().map(|(model, parameter)| FingerCount { model: (*model).into(), parameter: (*parameter).into() }).collect();
        refused(&card("w=1u"), &CompareOptions { finger_counts, ..options() }, reason);
    }
}

#[test]
fn junctions_of_several_fingers_have_to_be_ignored() {
    let schematic = "M1 d g s b nch w=1.48u l=130n ng=2 ad=0.2p as=0.4p pd=2u ps=3u nrs=1";
    refused(schematic, &options(), "its ad and nrd and pd at the drain or the source are those of all fingers together");
    refused(schematic, &ignoring(&["ad", "nrd"], options()), "ignore pd");
    assert!(with(&drawn(&[740, 740]), schematic, &ignoring(&["as", "pd", "nrs"], options())).unwrap().matched());
    // With one finger they are its own, and a layout that does not give them differs in them.
    let one = "M1 d g s b nch w=740n l=130n ng=1 ad=0.2p";
    let report = with(&drawn(&[740]), one, &options()).unwrap();
    let Verdict::Mismatched { mismatches, .. } = &report.verdict else { panic!("{:?}", report.verdict) };
    assert!(mismatches[0].to_string().starts_with("ad"), "{mismatches:?}");
}

proptest! {
    /// Any number of fingers of whole nanometres matches that many transistors, and no other number or width.
    #[test]
    fn fingers_and_transistors_agree_exactly(width in 1_u64..100_000, count in 1_u64..40, multiplier in 1_u64..4, other in 1_u64..100_000) {
        let schematic = format!("M1 d g s b nch w={}n l=130n ng={count} m={multiplier}", width * count);
        let layout = |width: u64, transistors: u64| format!("M1 d g s b nch w={width}n l=130n m={transistors}");
        prop_assert!(with(&layout(width, count * multiplier), &schematic, &options()).unwrap().matched());
        prop_assert_eq!(with(&layout(other, count * multiplier), &schematic, &options()).unwrap().matched(), other == width);
        prop_assert!(!with(&layout(width, count * multiplier + 1), &schematic, &options()).unwrap().matched());
        // A total that is no multiple is refused exactly if the quotient is no finite decimal.
        let mut rest = count;
        while rest % 2 == 0 { rest /= 2; }
        while rest % 5 == 0 { rest /= 5; }
        let uneven = format!("M1 d g s b nch w={other}n l=130n ng={count}");
        prop_assert_eq!(with(&uneven, &uneven, &options()).is_ok(), other % rest == 0, "{}", uneven);
    }
}
