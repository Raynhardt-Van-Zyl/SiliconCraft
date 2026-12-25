//! What a layout records about the instances that its cells were placed for (ADR 0010).

use serde_json::Value;
use siliconcraft_database::{InstanceId, LayoutLink};

use super::*;

const LAYOUT: ViewId = ViewId(5);
const SCHEMATIC: ViewId = ViewId(6);

/// The cell TOP with the instance MN = 7 in its schematic, and what was placed for it in its layout, 8.
fn placed() -> Result<Database> {
    let mut db = Database::new()?;
    let library = db.create_library("analog")?;
    let nmos = db.create_cell(library, "nmos")?;
    let generated = db.create_cell(library, "nmos_0123")?;
    let top = db.create_cell(library, "TOP")?;
    assert_eq!((db.add_view(top, ViewKind::Layout)?, db.add_view(top, ViewKind::Schematic)?), (LAYOUT, SCHEMATIC));
    let meant = db.place_instance(SCHEMATIC, nmos, "MN", Transform::default())?;
    let cell = db.place_for(LAYOUT, generated, meant, Transform::default())?;
    assert_eq!((meant, cell, db.next_id()), (InstanceId(7), InstanceId(8), 9));
    Ok(db)
}

/// The same with nothing recorded.
fn unrecorded(db: &Database) -> Result<Database> {
    let mut parts = db.to_parts();
    for view in &mut parts.views {
        if let Some(instance) = view.instances.get_mut(&InstanceId(8)) {
            instance.placed_for = None;
        }
    }
    Database::from_parts(parts)
}

fn saved(db: &Database) -> Result<Scratch> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    save(dir.path(), db)?;
    Ok(dir)
}

fn text(dir: &Scratch, name: &str) -> String {
    fs::read_to_string(dir.path().join(name)).unwrap()
}

#[test]
fn a_record_is_the_last_member_and_only_there_if_there_is_one() -> Result<()> {
    let db = placed()?;
    let dir = saved(&db)?;
    let with = text(&dir, "layouts/V5.json");
    assert!(with.contains("      \"parameters\": [],\n      \"placed_for\": 7\n    }"), "{with}");
    let opened = load(dir.path())?.1;
    assert_eq!((opened.layout_link(LAYOUT, InstanceId(8))?, &opened), (LayoutLink::To(InstanceId(7)), &db));

    // Every other file is the same, and so is the rest of this one.
    let bare = saved(&unrecorded(&db)?)?;
    let without = text(&bare, "layouts/V5.json");
    assert!(!snapshot(bare.path()).iter().any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("placed_for")));
    assert_eq!(with.replace(",\n      \"placed_for\": 7", ""), without);
    let others = |dir: &Scratch| snapshot(dir.path()).into_iter().filter(|(name, _)| name != "layouts/V5.json").collect::<Vec<_>>();
    assert_eq!(others(&dir), others(&bare));
    Ok(())
}

/// An instance as versions before this member read it.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct EarlierInstance {
    id: InstanceId,
    name: String,
    master: CellId,
    transform: Transform,
    array: Option<ArraySpec>,
    parameters: Vec<(String, String)>,
}

#[test]
fn an_earlier_version_refuses_a_record_and_does_not_drop_it() -> Result<()> {
    let read = |dir: &Scratch| {
        let view: Value = serde_json::from_str(&text(dir, "layouts/V5.json")).unwrap();
        serde_json::from_value::<EarlierInstance>(view["instances"][0].clone()).map(|instance| instance.id).map_err(|error| error.to_string())
    };
    let refused = read(&saved(&placed()?)?);
    assert!(refused.as_ref().is_err_and(|error| error.contains("unknown field `placed_for`")), "{refused:?}");
    assert_eq!(read(&saved(&unrecorded(&placed()?)?)?), Ok(InstanceId(8)));
    Ok(())
}

/// A merge by hand can leave a record of an instance that the other branch made, with a number that is not given out yet. Were it
/// kept, the next new instance would have that number.
#[test]
fn a_record_of_a_number_that_is_not_given_out_yet_is_gone_after_loading_and_saving() -> Result<()> {
    for number in ["9", "10", "18446744073709551615"] {
        let dir = saved(&placed()?)?;
        let path = dir.path().join("layouts/V5.json");
        write(&path, &text(&dir, "layouts/V5.json").replace("\"placed_for\": 7", &format!("\"placed_for\": {number}")))?;
        // Nothing stands in the way of opening it.
        let (identity, opened, _) = load_with_technology(dir.path())?;
        assert_eq!((&opened, opened.next_id()), (&unrecorded(&placed()?)?, 9), "{number}");

        // The next instance gets the number of the record, and the name of the placed cell after the other is gone.
        let mut next = opened.clone();
        next.remove_instance(SCHEMATIC, InstanceId(7))?;
        let nmos = CellId(2);
        assert_eq!(next.place_instance(SCHEMATIC, nmos, "MN", Transform::default())?, InstanceId(9));
        assert_eq!(next.layout_link(LAYOUT, InstanceId(8))?, LayoutLink::None);
        save_checked(dir.path(), &identity, &mut knows(&opened), &next)?;
        assert!(!text(&dir, "layouts/V5.json").contains("placed_for"), "{number}");
        let again = load(dir.path())?.1;
        assert_eq!((&again, again.layout_link(LAYOUT, InstanceId(8))?), (&next, LayoutLink::None), "{number}");
    }
    // One that no number can be is damage.
    let dir = saved(&placed()?)?;
    let path = dir.path().join("layouts/V5.json");
    write(&path, &text(&dir, "layouts/V5.json").replace("\"placed_for\": 7", "\"placed_for\": -7"))?;
    assert!(matches!(load(dir.path()), Err(Refusal::Invalid { .. })));
    Ok(())
}
