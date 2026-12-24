//! Abstract views in project files (ADR 0005).

use siliconcraft_database::{AbstractDefinition, CellClass, PinAttributes, PinDefinition, PinDirection, PinShape, PinUse, Symmetry};

use super::*;

const M1: LayerId = LayerId(11);

/// A cell with one supply pin in two `PORT` blocks and a blocked area.
fn abstracts() -> Result<Database> {
    let mut db = Database::new()?;
    let library = db.create_library("cells")?;
    let attributes = PinAttributes { direction: PinDirection::InOut, usage: PinUse::Power, shape: Some(PinShape::Abutment) };
    db.append_abstract(
        library,
        &AbstractDefinition {
            name: "INV".into(),
            outline: Rect { min: Point { x: -230, y: 0 }, max: Point { x: 1150, y: 2720 } },
            foreign: Some("INV".into()),
            class: Some(CellClass::CoreTiehigh),
            symmetry: Symmetry { x: true, y: false, r90: false },
            sites: vec!["unit".into()],
            pins: vec![PinDefinition { name: "VDD".into(), attributes, ports: vec![vec![(M1, rect(1, 2))], vec![(M1, rect(3, 4))]] }],
            obstructions: vec![(LayerId(12), rect(5, 6))],
        },
    )?;
    Ok(db)
}

const RECORD: &str = r#"  "abstract": {
    "outline": {
      "min": {
        "x": -230,
        "y": 0
      },
      "max": {
        "x": 1150,
        "y": 2720
      }
    },
    "foreign": "INV",
    "class": "core_tiehigh",
    "symmetry": {
      "x": true,
      "y": false,
      "r90": false
    },
    "sites": [
      "unit"
    ],
    "pins": [
      {
        "port": 5,
        "attributes": {
          "direction": "in_out",
          "usage": "power",
          "shape": "abutment"
        }
      }
    ],
    "later_ports": [
      {
        "shape": 7,
        "block": 1
      }
    ]
  }
}
"#;

#[test]
fn an_abstract_reopens_identical_with_its_record_at_the_end_of_the_view() -> Result<()> {
    let (a, b) = (Scratch::new(), Scratch::new());
    for dir in [&a, &b] {
        create(dir.path(), &manifest())?;
        save(dir.path(), &abstracts()?)?;
    }
    let files = snapshot(a.path());
    assert_eq!(files, snapshot(b.path()));
    let db = load(a.path())?.1;
    assert_eq!(db, abstracts()?);
    save(a.path(), &db)?;
    assert_eq!(snapshot(a.path()), files);

    let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, [".gitattributes", "design.json", "libraries/L1.json", "project.toml", "views/V3.json"]);
    let view = String::from_utf8_lossy(&files[4].1);
    assert!(view.starts_with("{\n  \"id\": 3,\n  \"cell\": 2,\n  \"kind\": \"abstract\",\n") && view.ends_with(RECORD), "{view}");

    // A view without a record has none in its file.
    let mut plain = design()?;
    let cell = plain.libraries().next().and_then(|library| library.cells.first().copied()).ok_or(Refusal::overflow("test"))?;
    let bare = plain.add_view(cell, ViewKind::Abstract)?;
    let c = Scratch::new();
    create(c.path(), &manifest())?;
    save(c.path(), &plain)?;
    assert!(snapshot(c.path()).iter().all(|(_, bytes)| !String::from_utf8_lossy(bytes).contains("\"abstract\":")));
    assert_eq!(load(c.path())?.1.view(bare)?.abstract_info, None);
    Ok(())
}

/// The file of a view as versions without abstracts read it.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct EarlierViewFile {
    id: ViewId,
    cell: CellId,
    kind: ViewKind,
    shapes: Vec<siliconcraft_database::Shape>,
    instances: Vec<siliconcraft_database::Instance>,
    nets: Vec<siliconcraft_database::Net>,
    ports: Vec<siliconcraft_database::Port>,
}

#[test]
fn an_earlier_version_refuses_an_abstract_and_does_not_drop_it() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), &abstracts()?)?;
    let files = snapshot(dir.path());
    let refused = serde_json::from_slice::<EarlierViewFile>(&files[4].1).map(|view| view.id).map_err(|error| error.to_string());
    assert!(refused.as_ref().is_err_and(|error| error.contains("unknown field `abstract`")), "{refused:?}");
    save(dir.path(), &design()?)?;
    let layout = snapshot(dir.path()).into_iter().find(|(name, _)| name == "layouts/V3.json").map(|(_, bytes)| bytes).unwrap_or_default();
    assert_eq!(serde_json::from_slice::<EarlierViewFile>(&layout).map(|view| view.id).ok(), Some(ViewId(3)));
    Ok(())
}

#[test]
fn a_damaged_record_is_refused() -> Result<()> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), &abstracts()?)?;
    let path = dir.path().join("views").join("V3.json");
    let text = fs::read_to_string(&path).map_err(|e| folder::io_error("test", &path, e))?;
    for (from, to, expected) in [
        ("\"port\": 5", "\"port\": 4", "it describes port PortId(4)"),
        ("\"shape\": 7", "\"shape\": 8", "needs a net and a block from 1"),
        ("\"usage\": \"power\"", "\"usage\": \"clock\"", "does not belong to port \"VDD\""),
        ("\"usage\": \"power\"", "\"usage\": \"heat\"", "views/V3.json"),
        ("\"x\": 1150", "\"x\": -230", "its outline has no area"),
        ("\"kind\": \"abstract\"", "\"kind\": \"symbol\"", "the view is a Symbol view"),
        ("\"sites\": [", "\"more\": 1,\n    \"sites\": [", "unknown field `more`"),
    ] {
        assert!(text.contains(from), "{from}");
        write(&path, &text.replacen(from, to, 1))?;
        let result = load(dir.path());
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains(expected)), "{expected}: {result:?}");
    }
    write(&path, &text)?;
    assert_eq!(load(dir.path())?.1, abstracts()?);
    Ok(())
}
