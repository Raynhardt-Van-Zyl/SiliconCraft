//! A made-up PDK in the form of the real one, with a mapping of its own. No name or number here comes from a real PDK.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::Kind::{Area, Enclosure, Extension, Space, SpaceBeside, Width};
use super::*;
use crate::{DesignRule, LayerId, SizeLimits, SpiceDefinition};

mod real;

const LICENCE: &str = "COPYING";
const AUTHORS: &str = "PEOPLE";
const LAYERS: &str = "tech/toy.lyp";
const TABLE: &str = "docs/rules.md";
const EXTRA: &str = "docs/more.md";
const VALUES: &str = "docs/rules.json";
const DOCUMENT: &str = "docs/rules.pdf";
const MODELS: &str = "models/mos.lib";
const RANGES: &str = "models/corner.lib";

const ACT: L = "Act.drawing";
const GATE: L = "Gate.drawing";
const PLUS: L = "Plus.drawing";
const WELL: L = "Well.drawing";
const CUT: L = "Cut.drawing";
const METAL: L = "M1.drawing";
const PIN: L = "M1.pin";

const fn layer(name: L, purpose: LayerPurpose, conducting: bool, conductor: Option<L>) -> LayerRow {
    LayerRow { name, purpose, conducting, conductor }
}

const fn row(id: &'static str, key: &'static str, sentence: u64, kind: Kind) -> CheckedRow {
    CheckedRow { id, key, sentence: Some(sentence), kind, minimum_only: false }
}

const fn device(name: &'static str, kind: DeviceKind, [implant, well]: [Option<L>; 2], tap: Option<L>, of: &'static str) -> DeviceRow {
    DeviceRow {
        name,
        kind,
        header: MODELS,
        ranges: RANGES,
        implant,
        well,
        marker: None,
        tap: TapRow { implant: tap, abutted: "T.s" },
        length: Range { of, least: Some("G.n") },
        width: Range { of: "", least: Some("A.w") },
    }
}

const TOY: Mapping = Mapping {
    number: 7,
    name: "toy",
    process: "A made-up process",
    repository: "https://example.org/toy",
    licence: ("Toy-1.0", "Toy Licence 1.0"),
    files: Files { licence: LICENCE, authors: AUTHORS, layers: LAYERS, rules: &[TABLE, EXTRA], values: VALUES, document: DOCUMENT },
    document_sha256: "e3b680f3d9209d3f544d0cf99bf1ccd9af2fc871a6916bd4d4b3ea1895706ac7",
    grid: "grid",
    layers: &[
        layer(ACT, LayerPurpose::Drawing, true, None),
        layer(GATE, LayerPurpose::Drawing, true, None),
        layer(PLUS, LayerPurpose::Drawing, false, None),
        layer(WELL, LayerPurpose::Drawing, false, None),
        layer(CUT, LayerPurpose::Drawing, false, None),
        layer(METAL, LayerPurpose::Drawing, true, None),
        layer(PIN, LayerPurpose::Pin, false, Some(METAL)),
    ],
    left_out: &[
        LeftOutRow { names: &["*.filler"], reason: "it is fill" },
        LeftOutRow { names: &["Coil.*"], reason: "it is a coil" },
        LeftOutRow { names: &["*"], reason: "nobody knows it" },
    ],
    vias: &[
        ViaRow { name: "on_act", bottom: ACT, cut: CUT, top: METAL, size: "C.w", spacing: "C.s" },
        ViaRow { name: "on_gate", bottom: GATE, cut: CUT, top: METAL, size: "C.w", spacing: "C.s" },
    ],
    transistor: TransistorLayers { active: ACT, gate: GATE, source_drain_via: "on_act", gate_via: "on_gate" },
    devices: &[
        device("toy_n", DeviceKind::Nmos, [None, None], Some(PLUS), "n"),
        device("toy_p", DeviceKind::Pmos, [Some(PLUS), Some(WELL)], None, "p"),
    ],
    checked: &[
        row("A.w", "A_w", 0xddcb_4cf6_c423_cb08, Width(ACT)),
        row("A.s", "A_s", 0x8f9f_dac3_2212_9e25, Space(ACT)),
        row("G.w", "G_w", 0x53f9_6f74_ed05_c231, Width(GATE)),
        row("G.a", "G_a", 0x5988_73e9_4a1b_20e6, Area(GATE)),
        row("G.x", "G_x", 0x3db1_de94_fbfd_82d6, Extension { layer: GATE, over: ACT }),
        CheckedRow { id: "C.w", key: "C_w", sentence: Some(0x5d0e_b436_72e3_91a5), kind: Width(CUT), minimum_only: true },
        row("C.s", "C_s", 0xb5dd_049d_5994_c887, Space(CUT)),
        row("C.e", "C_e", 0xd449_44a5_cf18_afa2, Enclosure { inner: CUT, outer: ACT, beside: Permission::Allowed }),
        CheckedRow {
            id: "C.e.low",
            key: "C_e_low",
            sentence: None,
            kind: Enclosure { inner: CUT, outer: ACT, beside: Permission::Allowed },
            minimum_only: false,
        },
        row("C.g", "C_g", 0xe69f_fa61_e33a_17bf, SpaceBeside { layer: CUT, other: GATE }),
        row("M.c", "M_c", 0xaf72_0c5a_6bef_3f9c, Enclosure { inner: CUT, outer: METAL, beside: Permission::Forbidden }),
        row("P.c", "", 0x4bbf_31eb_0e86_1cf1, Enclosure { inner: PIN, outer: METAL, beside: Permission::Forbidden }),
    ],
    unsupported: &[
        Group { left_out: false, reason: "it is about a tap", rules: &[("T.s", "T_s"), ("T.a", "T_a")], document_only: &[] },
        Group { left_out: false, reason: "it is about how much is covered", rules: &[("U.d", "U_d")], document_only: &[("D.o", "D_o"), ("D.p", "")] },
        Group { left_out: true, reason: "the package has no coils", rules: &[("L.o", "")], document_only: &[] },
    ],
    holds_with: &[("G.n", "G_n", "G.w")],
    relaxed: Some(("C.e", "in a low place", "C.e.low")),
    relied_on: &[("G.n", 0x3b6b_7afa_cfe1_b924), ("T.s", 0x90fb_e9f3_809f_1da5), ("T.a", 0x62a0_e7f3_46a5_5660)],
    conditions: &[
        Condition::NotAbove { limit: "G.n", other: "G.w" },
        Condition::SumAbove { sum: ["C.e.low", "A.s"], limit: "C.g" },
        Condition::SquareNotBelow { side: "T.s", area: "T.a" },
    ],
    helper_keys: &["C_nr"],
    unexplained_keys: &["X_1", "X_2"],
};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_COMMIT: &str = "76543210fedcba9876543210fedcba9876543210";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("siliconcraft-pdk-build-{}-{serial}", std::process::id()));
        fs::create_dir(&root).expect("scratch folder");
        Self(root)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, text).expect("file");
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The files of the made-up PDK.
struct Toy(BTreeMap<&'static str, String>);

impl Toy {
    fn new() -> Self {
        let layers = [
            (ACT, "1/0"),
            (GATE, "2/0"),
            (PLUS, "3/0"),
            (WELL, "4/0"),
            (CUT, "5/0"),
            (METAL, "6/0"),
            (PIN, "6/2"),
            ("M1.filler", "6/22"),
            ("Coil.drawing", "7/0"),
            ("New.drawing", "8/0"),
        ];
        let layers: String = layers
            .iter()
            .map(|(name, source)| format!(" <properties>\n  <name>{name}</name>\n  <source>{source}</source>\n </properties>\n"))
            .collect();
        let table = [
            ("A.w", "1.1. A.w Least width of act", "0.2"),
            ("A.s", "1.1. A.s Least  space of act", "0.3"),
            ("G.w", "1.2. G.w Least width of gate", "0.10"),
            ("G.n", "1.2. G.n Least width of gate for one kind", "0.1"),
            ("G.a", "1.2. G.a Least area of gate", "0.05"),
            ("G.x", "1.2. G.x Gate past act", "0.15"),
            ("C.w", "1.3. C.w Only width of cut", "0.1"),
            ("C.s", "1.3. C.s Least space of cut", "0.12"),
            ("C.e", "1.3. C.e Act around cut", "0.06"),
            ("C.g", "1.3. C.g Cut to gate", "0.05"),
            ("M.c", "1.4. M.c Metal around cut", "0"),
            ("P.c", "1.4. P.c Metal around its pin", "0.00"),
            ("T.s", "1.5. T.s Tap at a source", "0.25"),
            ("T.a", "1.5. T.a Area of a tap at a source", "0.06"),
        ];
        let rows: String = table.iter().map(|(id, sentence, value)| format!("| {id} | {sentence} | {value} |\n")).collect();
        let head = "| Rule | Description | Value |\n|---|---|---|\n";
        let extra = "| U.d | Share of \"act\" in percent. | 35.0 |\n| L.o | Coils keep away | - |\n| A.w | Least width of act | 0.200 |\n";
        let values = "{\"drc_rules\": {\"grid\": 0.005, \"A_w\": 0.2, \"A_s\": 0.3, \"G_w\": 0.1, \"G_n\": 0.1, \"G_a\": 0.05, \"G_x\": 0.15,\n\"C_w\": 0.1, \
                      \"C_s\": 0.12, \"C_nr\": 4, \"X_1\": 3.50, \"X_2\": \"No value\", \"C_e\": 0.06, \"C_e_low\": 0.04, \"C_g\": 0.05, \
                      \"M_c\": 0.0, \"T_s\": 0.25, \"T_a\": 0.06,\n\"U_d\": 0.35, \"D_o\": \"No value\"}}\n";
        let model = |name: &str| format!(".subckt {name} d g s b\n+ w=1u l=1u ng=1 m=1\n.ends\n");
        let ranges = "* Valid range for model: L = (0.1 - 5)um n\n* L = (0.1 - 6)um p\n* W = (0.2 - 4)um\n";
        Self(BTreeMap::from([
            (LICENCE, "   Toy Licence\n   1.0\n\nDo what you like.\n".to_owned()),
            (AUTHORS, "Nobody\n".to_owned()),
            (LAYERS, format!("<layer-properties>\n{layers}</layer-properties>\n")),
            (TABLE, format!("# Rules\n\n{head}{rows}")),
            (EXTRA, format!("{head}{extra}")),
            (VALUES, values.to_owned()),
            (DOCUMENT, "made-up rules document".to_owned()),
            (MODELS, model("toy_n") + &model("toy_p")),
            (RANGES, ranges.to_owned()),
        ]))
    }

    fn change(mut self, file: &'static str, from: &str, to: &str) -> Self {
        let text = self.0.get_mut(file).expect("file");
        assert_eq!(text.matches(from).count(), 1, "{from} in {file}");
        *text = text.replace(from, to);
        self
    }

    /// Write the PDK, build its package and load that.
    fn build(&self) -> Result<Built> {
        let scratch = Scratch::new();
        for (name, text) in &self.0 {
            scratch.write(&format!("pdk/{name}"), text);
        }
        let request = BuildRequest { source: &scratch.0.join("pdk"), revision: Some(COMMIT), packages: &scratch.0.join("packages") };
        let report = build(&request, &TOY)?;
        let technology = crate::load(&report.directory)?;
        Ok(Built { scratch, report, technology })
    }

    fn refused(&self) -> String {
        match self.build() {
            Err(Refusal::Unsupported { reason, .. }) => reason,
            Err(other) => panic!("{other}"),
            Ok(_) => panic!("built"),
        }
    }
}

struct Built {
    scratch: Scratch,
    report: BuildReport,
    technology: crate::Technology,
}

impl Built {
    fn description(&self, id: &str) -> &str {
        match &self.technology.rules.iter().find(|rule| rule.id == id).expect("rule").rule {
            DesignRule::Unsupported { description } => description,
            other => panic!("{id} is checked: {other:?}"),
        }
    }
}

#[test]
fn builds_a_package_that_loads_with_everything_in_it() {
    let Built { scratch, report, technology } = Toy::new().build().expect("package");
    assert_eq!((report.lock.name.as_str(), report.lock.version.as_str()), ("toy", "0123456789ab-7"));
    assert_eq!(report.directory, scratch.0.join("packages").join("toy").join("0123456789ab-7"));
    assert_eq!((report.revision.as_str(), report.revision_from, report.document_read), (COMMIT, RevisionSource::Stated, true));
    assert_eq!((&technology.lock, technology.process.as_str(), technology.grid), (&report.lock, "A made-up process", 5));

    let layers: Vec<_> = technology.layers.iter().map(|layer| (layer.id.0, layer.name.as_str(), layer.conducting, layer.conductor)).collect();
    let expected = [
        (1000, ACT, true, None),
        (2000, GATE, true, None),
        (3000, PLUS, false, None),
        (4000, WELL, false, None),
        (5000, CUT, false, None),
        (6000, METAL, true, None),
        (6002, PIN, false, Some(LayerId(6000))),
    ];
    assert_eq!(layers, expected);
    assert_eq!(technology.layer(PIN).expect("pin").gds, GdsLayer { layer: 6, datatype: 2 });

    let vias: Vec<_> =
        technology.vias.iter().map(|via| (via.name.as_str(), via.bottom.0, via.cut.0, via.top.0, via.cut_size, via.cut_spacing)).collect();
    assert_eq!(vias, [("on_act", 1000, 5000, 6000, 100, 120), ("on_gate", 2000, 5000, 6000, 100, 120)]);

    let [act, gate, cut, metal, pin] = [1000, 2000, 5000, 6000, 6002].map(LayerId);
    let (allowed, forbidden) = (Permission::Allowed, Permission::Forbidden);
    let checked = [
        ("A.w", DesignRule::MinWidth { layer: act, width: 200 }),
        ("A.s", DesignRule::MinSpacing { layer: act, other: None, overlap: forbidden, spacing: 300 }),
        ("G.w", DesignRule::MinWidth { layer: gate, width: 100 }),
        ("G.a", DesignRule::MinArea { layer: gate, area_nm2: 50_000 }),
        ("G.x", DesignRule::MinExtension { layer: gate, over: act, extension: 150 }),
        ("C.w (min)", DesignRule::MinWidth { layer: cut, width: 100 }),
        ("C.s", DesignRule::MinSpacing { layer: cut, other: None, overlap: forbidden, spacing: 120 }),
        ("C.e", DesignRule::MinEnclosure { inner: cut, outer: act, inner_beside_outer: allowed, enclosure: 60 }),
        ("C.e.low", DesignRule::MinEnclosure { inner: cut, outer: act, inner_beside_outer: allowed, enclosure: 40 }),
        ("C.g", DesignRule::MinSpacing { layer: cut, other: Some(gate), overlap: allowed, spacing: 50 }),
        ("M.c", DesignRule::MinEnclosure { inner: cut, outer: metal, inner_beside_outer: forbidden, enclosure: 0 }),
        ("P.c", DesignRule::MinEnclosure { inner: pin, outer: metal, inner_beside_outer: forbidden, enclosure: 0 }),
    ];
    let (rules, other): (Vec<_>, Vec<_>) = technology.rules.iter().partition(|rule| !matches!(rule.rule, DesignRule::Unsupported { .. }));
    assert_eq!(rules.iter().map(|rule| (rule.id.as_str(), rule.rule.clone())).collect::<Vec<_>>(), checked);
    assert_eq!(report.checked, checked.map(|(id, _)| id));
    let unsupported = [
        ("G.n", NotChecked::HoldsWith("G.w".to_owned())),
        ("C.w (max)", NotChecked::MaximumOf("C.w (min)".to_owned())),
        ("T.s", NotChecked::NoKind),
        ("T.a", NotChecked::NoKind),
        ("U.d", NotChecked::NoKind),
        ("L.o", NotChecked::LayerLeftOut),
        ("C.e (in a low place)", NotChecked::Relaxed("C.e.low".to_owned())),
        ("D.o", NotChecked::NoKind),
        ("D.p", NotChecked::NoKind),
        ("unexplained settings", NotChecked::Unexplained),
    ];
    assert_eq!(report.unsupported, unsupported.clone().map(|(id, why)| (id.to_owned(), why)));
    assert_eq!(other.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), unsupported.map(|(id, _)| id));

    let left_out: Vec<_> =
        report.left_out.iter().map(|layer| (layer.name.as_str(), layer.gds.layer, layer.gds.datatype, layer.reason.as_str())).collect();
    assert_eq!(left_out, [("M1.filler", 6, 22, "it is fill"), ("Coil.drawing", 7, 0, "it is a coil"), ("New.drawing", 8, 0, "nobody knows it")]);
}

#[test]
fn transistors_have_the_sizes_of_their_models() {
    let technology = Toy::new().build().expect("package").technology;
    let [nmos, pmos] = ["toy_n", "toy_p"].map(|name| technology.device(name).expect("device"));
    for (device, kind) in [(nmos, DeviceKind::Nmos), (pmos, DeviceKind::Pmos)] {
        assert_eq!((device.kind, device.spice_definition, device.spice_model.as_str()), (kind, SpiceDefinition::Subcircuit, device.name.as_str()));
        assert_eq!(device.terminals, ["d", "g", "s", "b"]);
        assert_eq!(device.parameters, ["w", "l", "ng", "m"]);
        assert_eq!((device.optional_parameters.as_slice(), device.finger_count.as_deref()), (&["ng".to_owned(), "m".to_owned()][..], Some("ng")));
    }
    let [nmos, pmos] = [nmos, pmos].map(|device| device.mos_layout().expect("layout"));
    assert_eq!((nmos.implant, nmos.well, pmos.implant, pmos.well), (None, None, Some(LayerId(3000)), Some(LayerId(4000))));
    let limits = |min, max| SizeLimits { min, max: Some(max) };
    assert_eq!((nmos.length, pmos.length, nmos.width, pmos.width), (limits(100, 5000), limits(100, 6000), limits(200, 4000), limits(200, 4000)));
    let taps = [nmos, pmos].map(|layout| layout.bulk_tap.as_ref().map(|tap| (tap.active, tap.implant, tap.via.as_str(), tap.abutted_min)));
    assert_eq!(taps, [Some(LayerId(3000)), None].map(|implant| Some((LayerId(1000), implant, "on_act", Some(250)))));
}

#[test]
fn an_unsupported_rule_shows_the_words_of_the_pdk_and_the_reason() {
    let built = Toy::new().build().expect("package");
    for (id, description) in [
        ("T.s", "Tap at a source. Value in the PDK: 0.25. Not checked: it is about a tap."),
        (
            "U.d",
            "Share of \"act\" in percent. Value in the PDK: 35.0 in the tables, 0.35 in the settings. Not checked: it is about how much is covered.",
        ),
        ("L.o", "Coils keep away. Not checked: the package has no coils."),
        ("G.n", "Least width of gate for one kind. Value in the PDK: 0.1. Not checked: it holds wherever G.w holds."),
        ("D.o", "Only the document of design rules has this rule. Value in the PDK: No value. Not checked: it is about how much is covered."),
        ("D.p", "Only the document of design rules has this rule. Not checked: it is about how much is covered."),
        (
            "unexplained settings",
            "The settings have values that no rule in the tables or in the document explains: X_1 is 3.50, X_2 is No value. Not checked: nothing says \
             what they limit.",
        ),
    ] {
        assert_eq!(built.description(id), description);
    }
    assert!(built.description("C.w (max)").ends_with("The smallest size is checked as \"C.w (min)\"."));
    assert!(
        built.description("C.e (in a low place)").contains("Value in the PDK: 0.04. Not checked: C.e is checked everywhere with its larger limit")
    );
}

/// Every one of these would make a checked rule, a layer or a transistor mean something else.
#[test]
fn a_change_that_matters_stops_the_build_and_is_named() {
    for (file, from, to, expected) in [
        (LICENCE, "Toy Licence", "Other Licence", "COPYING: it starts with \"Other Licence 1.0\", not with \"Toy Licence 1.0\""),
        (LAYERS, "<name>Cut.drawing", "<name>Cuts.drawing", "layer Cut.drawing: tech/toy.lyp does not have it"),
        (LAYERS, "5/0", "5/1000", "layer Cut.drawing: its datatype 1000 is not below 1000"),
        (LAYERS, "5/0", "4/0", "tech/toy.lyp: line 21: layers \"Well.drawing\" and \"Cut.drawing\" with the same source 4/0"),
        (TABLE, "| A.s | 1.1. A.s Least  space of act | 0.3 |\n", "", "rule A.s: the tables do not have it any more"),
        (TABLE, "| G.x |", "| N.w | New | 1 |\n| G.x |", "rule N.w: it is new in the tables: \"New\", 1"),
        (TABLE, "Gate past act", "Gate past act and well", "rule G.x: its text is now \"Gate past act and well\" (fingerprint 0x"),
        (TABLE, "Tap at a source |", "Tap beside a source |", "rule T.s: its text is now \"Tap beside a source\""),
        (TABLE, "0.15", "0.16", "rule G.x: its limit is 160 nm in the tables and 150 nm in the settings"),
        (TABLE, "0.15", "0.1505", "rule G.x: \"0.1505\" is no whole number of nanometres"),
        (TABLE, "0.15", "-", "rule G.x: \"-\" is no plain decimal number"),
        (TABLE, "| 0.05 |\n| G.x", "| 0.06 |\n| G.x", "rule G.a: its limit is 60000 nm2 in the tables and 50000 nm2 in the settings"),
        (EXTRA, "0.200", "0.21", "rule A.w: the tables have it twice with another text or value"),
        (VALUES, "\"C_nr\": 4", "\"C_nr\": 4, \"C_new\": 1", "setting C_new: it is new, with the value \"1\""),
        (VALUES, "\"C_nr\": 4, ", "", "setting C_nr: it is not there any more"),
        (VALUES, "\"C_e_low\": 0.04, ", "", "setting C_e_low: it is not there any more"),
        (VALUES, "\"X_1\": 3.50, ", "", "setting X_1: it is not there any more"),
        (VALUES, "\"C_nr\": 4", "\"A_w\": 0.2", "docs/rules.json: the setting \"A_w\" is there twice"),
        (VALUES, "0.005", "0.0055", "the setting grid: \"0.0055\" is no whole number"),
        (MODELS, "toy_n d g s b", "toy_n s g d b", "models/mos.lib: device toy_n: the terminals of toy_n are s g d b"),
        (RANGES, "* W = (0.2 - 4)um\n", "", "models/corner.lib: device toy_n: 0 ranges for W"),
        (RANGES, "0.1 - 5", "0.12 - 5", "rule G.n: its limit of 100 nm is not the smallest L of 120 nm that the model of toy_n has"),
    ] {
        let found = Toy::new().change(file, from, to).refused();
        assert!(found.contains(expected), "{to}: {found}");
        assert!(found.contains("mapping 7 of toy"), "{found}");
    }
}

#[test]
fn limits_that_no_longer_fit_together_stop_the_build() {
    let both = |toy: Toy, id: &str, from: &str, to: &str| {
        let key = id.replace('.', "_");
        let text = toy.0[TABLE].lines().find(|line| line.starts_with(&format!("| {id} |"))).expect("row").to_owned();
        toy.change(TABLE, &text, &text.replace(from, to)).change(VALUES, &format!("\"{key}\": {from}"), &format!("\"{key}\": {to}"))
    };
    for (id, from, to, expected) in [
        ("G.w", "0.1", "0.095", "rule G.n: its limit of 100 nm is above the 95 nm of G.w"),
        ("C.g", "0.05", "0.34", "rule C.g: its limit of 340 nm is not below the 40 nm of C.e.low plus the 300 nm of A.s"),
        ("T.a", "0.06", "0.0626", "rule T.a: its limit of 62600 nm2 is above a square with the 250 nm of T.s"),
    ] {
        let found = both(Toy::new(), id, from, to).refused();
        assert!(found.contains(expected), "{found}");
        assert!(found.contains("in 1 place(s)"), "{found}");
    }
    // One step less is fine.
    both(Toy::new(), "C.g", "0.05", "0.335").build().expect("package");
    both(Toy::new(), "T.a", "0.06", "0.0625").build().expect("package");
}

#[test]
fn one_refusal_names_every_change() {
    let toy = Toy::new().change(LAYERS, "<name>Cut.drawing", "<name>Cuts.drawing").change(TABLE, "Gate past act", "Gate over act");
    let found = toy.change(VALUES, "\"C_nr\"", "\"C_number\"").refused();
    for expected in ["in 4 place(s)", "layer Cut.drawing", "rule G.x", "setting C_nr:", "setting C_number:"] {
        assert!(found.contains(expected), "{expected}: {found}");
    }
    // A file that cannot be read is one problem, and not one for everything in it.
    let found = Toy::new().change(VALUES, "\"U_d\"", "U_d").refused();
    assert!(found.contains("in 1 place(s)") && found.contains("docs/rules.json: key must be a string"), "{found}");
    let rows: String = (0..100).map(|index| format!("| X.{index} | new | 1 |\n")).collect();
    let found = Toy::new().change(EXTRA, "| U.d |", &format!("{rows}| U.d |")).refused();
    assert!(found.contains("in 100 place(s)") && found.contains("\n  and 60 more") && found.lines().count() == 42, "{found}");
}

#[test]
fn a_change_that_no_check_uses_is_only_shown() {
    let built = Toy::new().change(EXTRA, "Coils keep away | - |", "Coils keep far away | 3.5 |").build().expect("package");
    assert_eq!(built.description("L.o"), "Coils keep far away. Value in the PDK: 3.5. Not checked: the package has no coils.");
    let row = " <properties>\n  <name>Newer.drawing</name>\n  <source>9/0</source>\n </properties>\n</layer-properties>";
    let built = Toy::new().change(LAYERS, "</layer-properties>", row).build().expect("package");
    assert!(built.report.left_out.iter().any(|layer| layer.name == "Newer.drawing" && layer.reason == "nobody knows it"));
    assert!(built.technology.layer_by_gds(GdsLayer { layer: 9, datatype: 0 }).is_err());
}

#[test]
fn a_rule_without_a_setting_takes_its_limit_from_the_tables() {
    let technology = Toy::new().change(TABLE, "0.00", "0.01").build().expect("package").technology;
    let rules = technology.rules_for(LayerId(6002)).expect("rules");
    assert!(
        matches!(rules.as_slice(), [rule] if rule.id == "P.c" && matches!(rule.rule, DesignRule::MinEnclosure { enclosure: 10, .. })),
        "{rules:?}"
    );
}

#[test]
fn an_unknown_rules_document_is_an_unchecked_rule() {
    assert!(Toy::new().build().expect("package").technology.rules.iter().all(|rule| rule.id != "rules document"));
    let built = Toy::new().change(DOCUMENT, "made-up", "other").build().expect("package");
    assert!(!built.report.document_read);
    assert_eq!(built.report.unsupported.last(), Some(&("rules document".to_owned(), NotChecked::Unread)));
    assert!(built.description("rules document").starts_with("The file docs/rules.pdf is another one than the document"));
    let mut toy = Toy::new();
    toy.0.remove(DOCUMENT);
    assert!(toy.build().expect("package").description("rules document").starts_with("The file docs/rules.pdf is missing."));
}

#[test]
fn the_same_files_give_the_same_package_everywhere() {
    let unix = Toy::new().build().expect("package");
    let mut toy = Toy::new();
    for (name, text) in &mut toy.0 {
        if *name != DOCUMENT {
            *text = text.replace('\n', "\r\n");
        }
    }
    let windows = toy.build().expect("package");
    assert_ne!(unix.report.directory, windows.report.directory);
    assert_eq!(unix.report.lock, windows.report.lock);
    // A package that a project is bound to must come out the same from a newer SiliconCraft, or the mapping needs a new number.
    assert_eq!(unix.report.lock.sha256, "69c85e99f0907065da73f32cd589d1020251035db2619a4f775043af5a25c883");
    let own_path = unix.scratch.0.to_str().expect("path").replace('\\', "\\\\");
    for entry in fs::read_dir(&unix.report.directory).expect("folder") {
        let path = entry.expect("entry").path();
        let text = fs::read_to_string(&path).expect("text");
        assert!(!text.contains('\r') && !text.contains(&own_path), "{}", path.display());
        assert!(path.extension().is_none() || text.starts_with("# "), "{}", path.display());
    }
}

#[test]
fn provenance_names_the_sources_and_what_was_left_out() {
    let built = Toy::new().build().expect("package");
    let text = fs::read_to_string(built.report.directory.join("provenance.toml")).expect("text");
    let table: toml::Table = toml::from_str(&text).expect("TOML");
    for (key, value) in [("repository", "https://example.org/toy"), ("revision", COMMIT), ("licence", "Toy-1.0")] {
        assert_eq!(table[key].as_str(), Some(value));
    }
    assert_eq!(table["files"].as_array().expect("files").len(), 9);
    assert!(text.contains("path = \"docs/rules.pdf\"\nsha256 = \"e3b680f3"), "{text}");
    // Somebody who checks the hash of a file from a Windows checkout has to know why it differs.
    assert!(text.contains("# The SHA-256 of a text is the one with LF at the end of its lines.\n"), "{text}");
    let hash = crate::fingerprint::lower_hex(<sha2::Sha256 as sha2::Digest>::digest(Toy::new().0[AUTHORS].as_bytes()));
    assert!(text.contains(&format!("path = \"PEOPLE\"\nsha256 = \"{hash}\"")), "{text}");
    assert!(text.contains("name = \"Coil.drawing\"\ngds_layer = 7\ngds_datatype = 0\nreason = \"it is a coil\""), "{text}");
    assert_eq!(fs::read_to_string(built.report.directory.join("LICENSE")).expect("licence"), Toy::new().0[LICENCE]);
}

#[test]
fn nothing_is_replaced_and_a_failure_leaves_nothing() {
    let scratch = Scratch::new();
    for (name, text) in &Toy::new().0 {
        scratch.write(&format!("pdk/{name}"), text);
    }
    let (source, packages) = (scratch.0.join("pdk"), scratch.0.join("packages"));
    let request = BuildRequest { source: &source, revision: Some(COMMIT), packages: &packages };
    let first = build(&request, &TOY).expect("package");
    assert!(matches!(build(&request, &TOY), Err(Refusal::Conflict { reason, .. }) if reason.contains("nothing replaces an installed package")));
    assert_eq!(crate::load(&first.directory).expect("package").lock, first.lock);
    assert_eq!(crate::list_installed(&packages).expect("packages"), [first.lock]);

    // This mapping asks for a via that the loader refuses, so the folder is written and removed again.
    let vias = &[ViaRow { name: "bad", bottom: CUT, cut: ACT, top: METAL, size: "C.w", spacing: "C.s" }];
    let request = BuildRequest { revision: Some(OTHER_COMMIT), ..request };
    assert!(matches!(build(&request, &Mapping { vias, ..TOY }), Err(Refusal::Invalid { reason, .. }) if reason.contains("must be conducting")));
    let folders: Vec<_> = fs::read_dir(packages.join("toy")).expect("folder").map(|entry| entry.expect("entry").file_name()).collect();
    assert_eq!(folders, ["0123456789ab-7"]);
}

#[test]
fn the_pdk_is_only_read() {
    let scratch = Scratch::new();
    for (name, text) in &Toy::new().0 {
        scratch.write(&format!("pdk/{name}"), text);
    }
    let source = scratch.0.join("pdk");
    let refused = |packages: PathBuf| match build(&BuildRequest { source: &source, revision: Some(COMMIT), packages: &packages }, &TOY) {
        Err(Refusal::Invalid { reason, .. }) => reason,
        other => panic!("{other:?}"),
    };
    for inside in [source.clone(), source.join("docs"), source.join("new/packages"), scratch.0.join("pdk/docs/..")] {
        assert!(refused(inside).contains("is inside the PDK"));
    }
    // Windows takes the way back out of a folder that does not exist, and other systems do not.
    let reason = refused(scratch.0.join("new/../pdk/packages"));
    assert!(reason.contains("goes through a folder that does not exist") || reason.contains("is inside the PDK"), "{reason}");
    assert!(!source.join("new").exists());
    // A name that only starts the same is another folder.
    build(&BuildRequest { source: &source, revision: Some(COMMIT), packages: &scratch.0.join("pdk-packages") }, &TOY).expect("package");
}

/// Whoever gives a wrong folder has to learn that, and not look for a commit first.
#[test]
fn a_folder_that_is_not_the_pdk_is_not_asked_for_its_revision() {
    let scratch = Scratch::new();
    scratch.write("pdk/docs/other.md", "");
    let (source, packages) = (scratch.0.join("pdk"), scratch.0.join("packages"));
    let request = BuildRequest { source: &source, revision: None, packages: &packages };
    for revision in [None, Some(COMMIT)] {
        let found = build(&BuildRequest { revision, ..request }, &TOY);
        assert!(matches!(&found, Err(Refusal::Io { reason, .. }) if reason.contains("COPYING")), "{found:?}");
    }
    for (name, text) in &Toy::new().0 {
        scratch.write(&format!("pdk/{name}"), text);
    }
    let found = build(&request, &TOY);
    assert!(matches!(&found, Err(Refusal::Invalid { reason, .. }) if reason.contains("State the commit")), "{found:?}");
    assert!(!packages.exists());
}

#[test]
fn a_folder_from_a_stopped_build_is_not_called_a_package() {
    let scratch = Scratch::new();
    for (name, text) in &Toy::new().0 {
        scratch.write(&format!("pdk/{name}"), text);
    }
    let (source, packages) = (scratch.0.join("pdk"), scratch.0.join("packages"));
    scratch.write("packages/toy/0123456789ab-7/LICENSE", "half");
    let request = BuildRequest { source: &source, revision: Some(COMMIT), packages: &packages };
    let found = build(&request, &TOY);
    assert!(
        matches!(&found, Err(Refusal::Conflict { reason, .. }) if reason.contains("0123456789ab-7 has no pdk.toml, so it is no package")
            && reason.contains("Delete it") && !reason.contains("installed")),
        "{found:?}"
    );
    // Somebody else may be writing it, so it stays as it is.
    assert_eq!(fs::read_to_string(packages.join("toy/0123456789ab-7/LICENSE")).expect("file"), "half");
}

#[test]
fn a_missing_or_strange_file_is_named() {
    let mut toy = Toy::new();
    toy.0.remove(RANGES);
    assert!(matches!(toy.build(), Err(Refusal::Io { reason, .. }) if reason.contains("corner.lib")));
    let scratch = Scratch::new();
    for (name, text) in &Toy::new().0 {
        scratch.write(&format!("pdk/{name}"), text);
    }
    let request = BuildRequest { source: &scratch.0.join("pdk"), revision: Some(COMMIT), packages: &scratch.0.join("packages") };
    scratch.write("pdk/docs/more.md", b"| Rule | \xff |");
    assert!(matches!(build(&request, &TOY), Err(Refusal::Invalid { reason, .. }) if reason.contains("more.md") && reason.contains("utf-8")));
    scratch.write("pdk/docs/more.md", vec![b' '; 4 * 1024 * 1024 + 1]);
    assert!(matches!(build(&request, &TOY), Err(Refusal::Unsupported { reason, .. }) if reason.contains("more.md is longer than 4194304 bytes")));
}

#[test]
fn the_revision_comes_from_git_or_from_the_caller() {
    let head = "ref: refs/heads/main\n";
    let packed = format!("# pack-refs with: peeled\n{OTHER_COMMIT} refs/heads/other\n{COMMIT} refs/heads/main\n^{OTHER_COMMIT}\n");
    let line = format!("{COMMIT}\n");
    for files in [
        &[("HEAD", line.as_str())][..],
        &[("HEAD", head), ("refs/heads/main", &line)],
        &[("HEAD", head), ("packed-refs", &packed)],
        &[("HEAD", head), ("refs/heads/main", &line), ("packed-refs", &packed.replace(COMMIT, OTHER_COMMIT))],
    ] {
        let scratch = Scratch::new();
        files.iter().for_each(|(name, text)| scratch.write(&format!(".git/{name}"), text));
        let git = Ok((COMMIT.to_owned(), RevisionSource::Git));
        assert_eq!(revision::find(&scratch.0, None), git);
        assert_eq!(revision::find(&scratch.0, Some(COMMIT)), git);
        let other = revision::find(&scratch.0, Some(OTHER_COMMIT));
        assert!(
            matches!(other, Err(Refusal::Conflict { reason, .. }) if reason.contains(&format!("is at revision {COMMIT}, not at {OTHER_COMMIT}")))
        );
    }
}

#[test]
fn a_copy_that_does_not_say_its_revision_needs_it() {
    let head = "ref: refs/heads/main\n";
    for (files, expected) in [
        (&[][..], "it has no .git folder"),
        (&[(".git", "gitdir: elsewhere\n")], "its .git is a file"),
        (&[(".git/config", "")], ".git has no HEAD"),
        (&[(".git/HEAD", head)], ".git has no commit for refs/heads/main"),
        (&[(".git/HEAD", head), (".git/packed-refs", "0123 refs/heads/main\n")], "no commit for refs/heads/main"),
        (&[(".git/HEAD", head), (".git/refs/heads/main", "ref: refs/heads/other\n")], ".git/refs/heads/main holds no commit"),
        (&[(".git/HEAD", "ref: refs/../../secret\n")], "names neither a commit nor a branch"),
        (&[(".git/HEAD", "ref: refs/heads/a:b\n")], "names neither a commit nor a branch"),
        (&[(".git/HEAD", "ref: secret\n")], "names neither a commit nor a branch"),
        (&[(".git/HEAD", "")], "names neither a commit nor a branch"),
    ] {
        let scratch = Scratch::new();
        files.iter().for_each(|(name, text)| scratch.write(name, text));
        let found = revision::find(&scratch.0, None);
        assert!(
            matches!(&found, Err(Refusal::Invalid { reason, .. }) if reason.contains(expected) && reason.contains("State the commit")),
            "{found:?}"
        );
        assert_eq!(revision::find(&scratch.0, Some(COMMIT)), Ok((COMMIT.to_owned(), RevisionSource::Stated)));
    }
    let scratch = Scratch::new();
    for stated in ["", "0123456789ab", &COMMIT.to_uppercase(), &format!("{COMMIT}\n"), &"g".repeat(40)] {
        assert!(matches!(revision::find(&scratch.0, Some(stated)), Err(Refusal::Invalid { reason, .. }) if reason.contains("40 hexadecimal digits")));
    }
}

/// The mapping for the real PDK is only names, so this needs no file of the PDK.
#[test]
fn the_real_mapping_names_everything_once_and_every_name_leads_somewhere() {
    let mapping = &ihp_sg13g2::MAPPING;
    let mut ids = BTreeSet::new();
    for (id, _) in mapping.table_rules().chain(mapping.document_rules()) {
        assert!(ids.insert(id), "{id} is there twice");
    }
    let layers: BTreeMap<_, _> = mapping.layers.iter().map(|row| (row.name, row)).collect();
    assert_eq!(layers.len(), mapping.layers.len());
    let checked: BTreeMap<_, _> = mapping.checked.iter().map(|row| (row.id, row)).collect();
    for row in mapping.checked {
        assert!(row.sentence.is_some() || !row.key.is_empty(), "{} has no source for its limit", row.id);
        let (first, second) = match row.kind {
            Width(layer) | Space(layer) | Area(layer) => (layer, layer),
            SpaceBeside { layer, other } => (layer, other),
            Enclosure { inner, outer, .. } => (inner, outer),
            Extension { layer, over } => (layer, over),
        };
        assert!(layers.contains_key(first) && layers.contains_key(second), "{}", row.id);
    }
    for row in mapping.layers {
        assert!(row.conductor.is_none_or(|conductor| layers[conductor].conducting), "{}", row.name);
        assert!(!matches!(row.purpose, LayerPurpose::Pin) || row.conductor.is_some(), "{}", row.name);
        // DRC reads what a conductor or a cut is drawn with, so a layer that only marks something has no checked rule.
        let has_rule = mapping.checked.iter().any(|rule| matches!(rule.kind, Width(layer) | Space(layer) | Area(layer) if layer == row.name));
        assert!(!has_rule || matches!(row.purpose, LayerPurpose::Drawing), "{}", row.name);
    }
    for via in mapping.vias {
        assert!(layers[via.bottom].conducting && layers[via.top].conducting && layers.contains_key(via.cut));
        for (rule, spacing) in [(via.size, false), (via.spacing, true)] {
            assert!(matches!((&checked[rule].kind, spacing), (Width(cut), false) | (Space(cut), true) if *cut == via.cut), "{rule}");
        }
    }
    for device in mapping.devices {
        for layer in [device.implant, device.well, device.marker, device.tap.implant].into_iter().flatten() {
            assert!(layers.contains_key(layer), "{layer}");
        }
        for id in [Some(device.tap.abutted), device.length.least, device.width.least].into_iter().flatten() {
            assert!(mapping.key_of(id).is_some(), "{id}");
            assert!(checked.contains_key(id) || mapping.relied_on.iter().any(|&(known, _)| known == id), "nothing ties {id} to its text");
        }
    }
    for &(id, _, other) in mapping.holds_with {
        assert!(checked.contains_key(other) && mapping.relied_on.iter().any(|&(known, _)| known == id), "{id}");
    }
    let (id, _, other) = mapping.relaxed.expect("relaxed rule");
    assert!(checked.contains_key(id) && checked.contains_key(other));
    for condition in mapping.conditions {
        let ids = match *condition {
            Condition::NotAbove { limit, other } => vec![limit, other],
            Condition::SumAbove { sum: [first, second], limit } => vec![first, second, limit],
            Condition::SquareNotBelow { side, area } => vec![side, area],
        };
        for id in ids {
            assert!(checked.contains_key(id) || mapping.relied_on.iter().any(|&(known, _)| known == id), "nothing ties {id} to its text");
        }
    }
    let groups = mapping.unsupported;
    assert!(
        groups
            .iter()
            .all(|group| !group.reason.is_empty() && !group.reason.ends_with('.') && !(group.rules.is_empty() && group.document_only.is_empty()))
    );
    assert_eq!(mapping.left_out.last().expect("last reason").names, ["*"]);
    let mut others = BTreeSet::new();
    let of_a_rule = |key: &str| mapping.table_rules().chain(mapping.document_rules()).any(|(_, used)| used == key);
    assert!(mapping.helper_keys.iter().chain(mapping.unexplained_keys).all(|key| others.insert(key) && !of_a_rule(key)));
}

/// A rule on the wrong layer would check nothing that the PDK asks for. This sees one without the PDK if a layer lost its rule by
/// it. The test on the real files compares every rule with its text.
#[test]
fn every_drawn_layer_of_the_real_mapping_has_its_rules() {
    let mapping = &ihp_sg13g2::MAPPING;
    let count = |fits: &dyn Fn(&Kind) -> bool| mapping.checked.iter().filter(|row| fits(&row.kind)).count();
    for row in mapping.layers.iter().filter(|row| matches!(row.purpose, LayerPurpose::Drawing)) {
        assert_eq!(count(&|kind| matches!(kind, Width(layer) if *layer == row.name)), 1, "width of {}", row.name);
        assert_eq!(count(&|kind| matches!(kind, Space(layer) if *layer == row.name)), 1, "space of {}", row.name);
    }
    for row in mapping.layers.iter().filter(|row| matches!(row.purpose, LayerPurpose::Pin)) {
        let conductor = row.conductor.expect("conductor");
        assert_eq!(count(&|kind| matches!(kind, Enclosure { inner, outer, .. } if (*inner, *outer) == (row.name, conductor))), 1, "{}", row.name);
    }
    for via in mapping.vias {
        for plate in [via.bottom, via.top] {
            assert!(
                count(&|kind| matches!(kind, Enclosure { inner, outer, .. } if (*inner, *outer) == (via.cut, plate))) > 0,
                "{} in {plate}",
                via.name
            );
        }
    }
    // Only a cut that may end on another layer instead may lie outside. Everywhere else that would hide a missing plate.
    for row in mapping.checked {
        if let Enclosure { inner, outer, beside } = row.kind {
            let ends: BTreeSet<_> = mapping.vias.iter().filter(|via| via.cut == inner).map(|via| via.bottom).collect();
            assert_eq!(beside == Permission::Allowed, ends.len() > 1 && ends.contains(outer), "{}", row.id);
        }
    }
    // The tables lack these two, so no text ties them to their layers. The document says how far the source and drain reach past the
    // gate, and which margin a contact in active has inside a marker.
    let kind = |id: &str| mapping.checked.iter().find(|row| row.id == id).expect("rule").kind;
    assert!(matches!(kind("Act.c"), Extension { layer, over } if (layer, over) == (mapping.transistor.active, mapping.transistor.gate)));
    let margin = |id: &str| if let Enclosure { inner, outer, .. } = kind(id) { Some((inner, outer)) } else { None };
    assert!(margin("Cnt.c").is_some() && margin("Cnt.c.digibnd") == margin("Cnt.c"));
}
