//! What the merge does with the records which instance a cell was placed for. The examples are those of ADR 0010, and random
//! edits on three branches are compared with a model that knows which instance was meant without looking at a number.

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use super::*;
use crate::LayoutLink;

const NMOS: CellId = CellId(2);
const PMOS: CellId = CellId(3);
const DRAWN: CellId = CellId(4);
const WIDE: CellId = CellId(5);
const INV: CellId = CellId(6);
const SCHEMATIC: ViewId = ViewId(7);
const LAYOUT: ViewId = ViewId(8);

/// A cell INV with an empty schematic and an empty layout, two devices to place in the first and two drawn cells for the
/// second. The next identifier is 9.
fn empty() -> Result<Database> {
    let mut db = Database::new()?;
    db.create_library("analog")?;
    for (name, id) in [("nmos", NMOS), ("pmos", PMOS), ("drawn", DRAWN), ("wide", WIDE), ("INV", INV)] {
        assert_eq!(db.create_cell(LIBRARY, name)?, id);
    }
    assert_eq!((db.add_view(INV, ViewKind::Schematic)?, db.add_view(INV, ViewKind::Layout)?), (SCHEMATIC, LAYOUT));
    Ok(db)
}

/// An instance of a transistor in the schematic.
fn draw(db: &mut Database, name: &str, x: i64) -> Result<InstanceId> {
    let id = db.place_instance(SCHEMATIC, NMOS, name, at(x))?;
    db.set_parameter(SCHEMATIC, id, "w", "1u")?;
    Ok(id)
}

fn by_name<'d>(db: &'d Database, view: ViewId, name: &str) -> Option<&'d Instance> {
    db.view(view).ok()?.instances.values().find(|instance| instance.name == name)
}

fn id_of(db: &Database, view: ViewId, name: &str) -> InstanceId {
    by_name(db, view, name).unwrap().id
}

/// Place a cell for the instance with this name.
fn place(db: &mut Database, name: &str, x: i64) -> Result<()> {
    db.place_for(LAYOUT, DRAWN, id_of(db, SCHEMATIC, name), at(x)).map(drop)
}

fn draw_wire(db: &mut Database) -> Result<()> {
    db.insert_shape(LAYOUT, LayerId(1), rect(3)).map(drop)
}

fn remove(db: &mut Database, view: ViewId, name: &str) -> Result<()> {
    db.remove_instance(view, id_of(db, view, name)).map(drop)
}

fn set_width(db: &mut Database, name: &str, value: &str) -> Result<()> {
    db.set_parameter(SCHEMATIC, id_of(db, SCHEMATIC, name), "w", value).map(drop)
}

/// M1 and M2 in the schematic.
fn drawn() -> Result<Database> {
    edited(&empty()?, |db| {
        draw(db, "M1", 0)?;
        draw(db, "M2", 50).map(drop)
    })
}

/// The same, with a cell in the layout for each.
fn placed_both() -> Result<Database> {
    edited(&drawn()?, |db| {
        place(db, "M1", 0)?;
        place(db, "M2", 9)
    })
}

/// The names of the placed cells whose record leads to the instance of their name.
fn followed(db: &Database) -> Vec<&str> {
    let layout = db.view(LAYOUT).unwrap();
    let mut names = Vec::new();
    for placed in layout.instances.values() {
        match db.layout_link(LAYOUT, placed.id).unwrap() {
            LayoutLink::To(target) => {
                assert_eq!(target, id_of(db, SCHEMATIC, &placed.name));
                names.push(placed.name.as_str());
            }
            LayoutLink::None => assert_eq!(placed.placed_for, None),
            LayoutLink::Gone(_) => {}
        }
    }
    names
}

/// The name of a placed cell that lost its record, the side that it is from, and why.
type Lost = (String, Side, LinkLoss);

/// Merge, and give the cells that are followed and those that are dropped.
fn links(base: &Database, ours: &Database, theirs: &Database) -> Result<(Vec<String>, Vec<Lost>)> {
    let merged = merged(base, ours, theirs)?;
    assert!(merged.dropped_links.iter().all(|dropped| dropped.view == layout("INV")));
    for dropped in &merged.dropped_links {
        assert_eq!(by_name(&merged.database, LAYOUT, &dropped.placed).unwrap().placed_for, None);
    }
    let dropped = merged.dropped_links.iter().map(|dropped| (dropped.placed.clone(), dropped.from, dropped.why)).collect();
    Ok((followed(&merged.database).into_iter().map(str::to_owned).collect(), dropped))
}

/// Both orders of the sides, where nothing but the name of a side depends on it.
#[track_caller]
fn assert_links(base: &Database, ours: &Database, theirs: &Database, kept: &[&str], lost: &[(&str, Side, LinkLoss)]) {
    for (ours, theirs, exchanged) in [(ours, theirs, false), (theirs, ours, true)] {
        let (followed, dropped) = links(base, ours, theirs).unwrap();
        let lost: Vec<_> = lost.iter().map(|&(name, side, why)| (name.to_owned(), if exchanged { side.other() } else { side }, why)).collect();
        assert_eq!((followed, dropped), (kept.iter().map(|&name| name.to_owned()).collect(), lost), "exchanged: {exchanged}");
    }
}

#[test]
fn a_link_stays_where_the_layout_or_the_instance_is_as_it_was() -> Result<()> {
    let base = placed_both()?;
    let wired = edited(&base, draw_wire)?;
    let changed = edited(&base, |db| set_width(db, "M1", "2u"))?;
    let elsewhere = edited(&base, |db| db.add_view(INV, ViewKind::Symbol).map(drop))?;
    let moved = edited(&base, |db| {
        db.move_instance(SCHEMATIC, id_of(db, SCHEMATIC, "M1"), at(7))?;
        set_width(db, "M1", "2u")
    })?;
    let both: &[&str] = &["M1", "M2"];
    // Nobody touches the layout, or one side wires cells that were placed before. The cells are the same on both sides.
    for (one, two) in [(&elsewhere, &changed), (&wired, &changed), (&wired, &moved), (&wired, &elsewhere)] {
        assert_links(&base, one, two, both, &[]);
    }
    // One side changes both views.
    let all = edited(&changed, |db| {
        remove(db, LAYOUT, "M2")?;
        place(db, "M2", 30)
    })?;
    assert_links(&base, &all, &elsewhere, both, &[]);
    // Only one side has the schematic, or each side has one view.
    let none = empty()?;
    let schematic_there = edited(&none, |db| draw(db, "M1", 0).map(drop))?;
    assert_links(&none, &edited(&schematic_there, |db| place(db, "M1", 0))?, &edited(&none, |db| add_cell(db, "BUF", 1).map(drop))?, &["M1"], &[]);
    Ok(())
}

#[test]
fn a_link_goes_if_the_instance_cannot_be_shown_to_be_the_same() -> Result<()> {
    let base = drawn()?;
    let placed = edited(&base, |db| {
        place(db, "M1", 0)?;
        place(db, "M2", 9)
    })?;
    let changed = edited(&base, |db| set_width(db, "M1", "2u"))?;
    assert_links(&base, &placed, &changed, &["M2"], &[("M1", Side::Ours, LinkLoss::Differs)]);
    let removed = edited(&base, |db| remove(db, SCHEMATIC, "M1"))?;
    assert_links(&base, &placed, &removed, &["M2"], &[("M1", Side::Ours, LinkLoss::NotThere)]);
    // It is redrawn at another place, as another device, or at the same place with everything as it was.
    type Redraw = fn(&mut Database) -> Result<()>;
    let redrawn: [(Redraw, bool); 3] = [
        (|db| draw(db, "M1", 77).map(drop), false),
        (
            |db| {
                let id = db.place_instance(SCHEMATIC, PMOS, "M1", at(0))?;
                db.set_parameter(SCHEMATIC, id, "w", "1u").map(drop)
            },
            false,
        ),
        (|db| draw(db, "M1", 0).map(drop), true),
    ];
    for (redraw, is_same) in redrawn {
        let theirs = edited(&removed, redraw)?;
        let lost = [("M1", Side::Ours, LinkLoss::Differs)];
        let (kept, lost): (&[&str], &[_]) = if is_same { (&["M1", "M2"], &[]) } else { (&["M2"], &lost) };
        assert_links(&base, &placed, &theirs, kept, lost);
    }
    // The placed cells were for M1 and M2 already, and one side has drawn another M1 since.
    let base = placed;
    let wired = edited(&base, draw_wire)?;
    let other = edited(&base, |db| {
        remove(db, SCHEMATIC, "M1")?;
        draw(db, "M1", 77).map(drop)
    })?;
    assert_links(&base, &wired, &other, &["M2"], &[("M1", Side::Ours, LinkLoss::Differs)]);
    // The same, and that side has placed the cell again for it, where the old one was.
    let again = edited(&other, |db| {
        remove(db, LAYOUT, "M1")?;
        place(db, "M1", 0)
    })?;
    let take = BTreeMap::from([(layout("INV"), Side::Ours)]);
    let joined = joined(merge(Versions { base: &base, ours: &wired, theirs: &again }, &take, [true; 2])?)?;
    assert_eq!((followed(&joined.database), joined.dropped_links), (vec!["M1", "M2"], vec![]));
    Ok(())
}

/// The number of an instance says nothing: here one number is M1 on one side and M2 on the other one.
#[test]
fn equal_numbers_of_different_instances_do_not_mix() -> Result<()> {
    let base = empty()?;
    let ours = edited(&base, |db| {
        assert_eq!(draw(db, "M1", 0)?, InstanceId(9));
        place(db, "M1", 0)
    })?;
    let theirs = edited(&base, |db| {
        assert_eq!((draw(db, "M2", 0)?, draw(db, "M1", 5)?), (InstanceId(9), InstanceId(10)));
        place(db, "M2", 0)?;
        place(db, "M1", 9)
    })?;
    let take = |schematic, layout_of| {
        let take = BTreeMap::from([(view("INV", ViewKind::Schematic), schematic), (layout("INV"), layout_of)]);
        let merged = joined(merge(Versions { base: &base, ours: &ours, theirs: &theirs }, &take, [true; 2])?)?;
        let lost: Vec<_> = merged.dropped_links.iter().map(|dropped| (dropped.placed.clone(), dropped.from, dropped.why)).collect();
        Ok::<_, Refusal>((followed(&merged.database).join(" "), lost))
    };
    assert_eq!(take(Side::Ours, Side::Ours)?, ("M1".into(), vec![]));
    assert_eq!(take(Side::Theirs, Side::Theirs)?, ("M2 M1".into(), vec![]));
    let lost = |name: &str, side, why| (name.to_owned(), side, why);
    assert_eq!(take(Side::Theirs, Side::Ours)?, (String::new(), vec![lost("M1", Side::Ours, LinkLoss::Differs)]));
    let of_theirs = vec![lost("M1", Side::Theirs, LinkLoss::Differs), lost("M2", Side::Theirs, LinkLoss::NotThere)];
    assert_eq!(take(Side::Ours, Side::Theirs)?, (String::new(), of_theirs));

    // Both have drawn one M1 with other numbers, and the layout goes on with that of the result.
    let late = edited(&base, |db| {
        draw_wire(db)?;
        remove_wire(db)?;
        assert_eq!(draw(db, "M1", 0)?, InstanceId(10));
        place(db, "M1", 0)?;
        draw_wire(db)
    })?;
    assert_links(&base, &edited(&base, |db| draw(db, "M1", 0).map(drop))?, &late, &["M1"], &[]);
    Ok(())
}

fn remove_wire(db: &mut Database) -> Result<()> {
    let shape = *db.view(LAYOUT)?.shapes.keys().next().unwrap();
    db.remove_shape(LAYOUT, shape).map(drop)
}

/// Two branches draw another M1 with one number. A third one is a merge into the second with its schematic. Base of the next
/// merge into the first then has the first M1 at that number, and an object that is followed through base would be taken for it.
#[test]
fn a_number_of_base_is_no_evidence() -> Result<()> {
    let start = empty()?;
    let first = edited(&start, |db| draw(db, "M1", 0).map(drop))?;
    let second = edited(&start, |db| draw(db, "M1", 70).map(drop))?;
    assert_eq!((id_of(&first, SCHEMATIC, "M1"), id_of(&second, SCHEMATIC, "M1")), (InstanceId(9), InstanceId(9)));
    let take = BTreeMap::from([(view("INV", ViewKind::Schematic), Side::Ours)]);
    let third = joined(merge(Versions { base: &start, ours: &second, theirs: &first }, &take, [true; 2])?)?.database;
    assert_eq!(id_of(&third, SCHEMATIC, "M1"), InstanceId(9));

    let ours = edited(&first, |db| place(db, "M1", 0))?;
    assert_links(&first, &ours, &third, &[], &[("M1", Side::Ours, LinkLoss::Differs)]);
    Ok(())
}

#[test]
fn a_link_that_led_nowhere_is_dropped_or_stays_so_with_its_schematic() -> Result<()> {
    let base = edited(&placed_both()?, |db| {
        remove(db, SCHEMATIC, "M1")?;
        draw(db, "M1", 0).map(drop)
    })?;
    assert_eq!(followed(&base), ["M2"]);
    let wired = edited(&base, draw_wire)?;
    let changed = edited(&base, |db| set_width(db, "M2", "2u"))?;
    // The layout is from ours, and the schematic from theirs.
    let (kept, lost) = links(&base, &wired, &changed)?;
    assert_eq!((kept, lost), (vec!["M2".to_owned()], vec![("M1".to_owned(), Side::Ours, LinkLoss::WasGone)]));
    // Both are as in ours. The layout of theirs is not in the result.
    let elsewhere = edited(&base, |db| add_cell(db, "BUF", 1).map(drop))?;
    let merged = merged(&base, &wired, &elsewhere)?;
    assert_eq!((followed(&merged.database), merged.dropped_links), (vec!["M2"], vec![]));
    assert_eq!(by_name(&merged.database, LAYOUT, "M1").unwrap().placed_for, Some(InstanceId(9)));
    // Both are from theirs, whose numbers mean nothing in the result.
    let both = edited(&changed, draw_wire)?;
    let (kept, lost) = links(&base, &elsewhere, &both)?;
    assert_eq!((kept, lost), (vec!["M2".to_owned()], vec![("M1".to_owned(), Side::Theirs, LinkLoss::WasGone)]));
    Ok(())
}

#[test]
fn a_schematic_that_is_gone_takes_the_links_along() -> Result<()> {
    let base = placed_both()?;
    let mut parts = base.to_parts();
    parts.views.retain(|view| view.id != SCHEMATIC);
    parts.cells.iter_mut().for_each(|cell| cell.views.retain(|view| *view != SCHEMATIC));
    parts.revision.0 += 1;
    let without = Database::from_parts(parts)?;
    let wired = edited(&base, draw_wire)?;
    let lost = ["M1", "M2"].map(|name| (name, Side::Ours, LinkLoss::NotThere));
    let merged = merged(&base, &wired, &without)?;
    assert_eq!(merged.dropped_links.len(), 2);
    assert_links_one(&base, &wired, &without, &lost)?;
    // Ours has none, and theirs only wires. The records in ours led nowhere before.
    let ours = edited(&without, |db| db.set_read_only(LIBRARY, true))?;
    let was_gone = ["M1", "M2"].map(|name| (name, Side::Theirs, LinkLoss::NotThere));
    assert_links_one(&base, &ours, &wired, &was_gone)
}

fn assert_links_one(base: &Database, ours: &Database, theirs: &Database, lost: &[(&str, Side, LinkLoss)]) -> Result<()> {
    let lost: Vec<_> = lost.iter().map(|&(name, side, why)| (name.to_owned(), side, why)).collect();
    assert_eq!(links(base, ours, theirs)?, (vec![], lost));
    Ok(())
}

/// Both branches place the same cell at the same place for one instance, so the layouts hold the same.
#[test]
fn the_same_placement_on_both_sides_is_one() -> Result<()> {
    let base = drawn()?;
    let ours = edited(&base, |db| place(db, "M1", 0))?;
    let theirs = edited(&base, |db| {
        draw_wire(db)?;
        remove_wire(db)?;
        place(db, "M1", 0)
    })?;
    assert_links(&base, &ours, &theirs, &["M1"], &[]);
    // With one that is not recorded it is a conflict, because what the person did differs.
    let by_hand = edited(&base, |db| db.place_instance(LAYOUT, DRAWN, "M1", at(0)).map(drop))?;
    assert_eq!(conflicts(&base, &ours, &by_hand)?.len(), 1);
    Ok(())
}

/// A layout that nobody has touched is no change, whatever has become of the schematic.
#[test]
fn a_record_that_leads_nowhere_now_is_no_change_of_the_layout() -> Result<()> {
    let base = placed_both()?;
    let removed = edited(&base, |db| remove(db, SCHEMATIC, "M1"))?;
    let wired = edited(&base, draw_wire)?;
    for (ours, theirs) in [(&removed, &wired), (&wired, &removed)] {
        let merged = merged(&base, ours, theirs)?;
        let changed: Vec<_> = merged.changes.iter().map(|(_, place, _)| place.clone()).collect();
        assert_eq!(changed.len(), 2, "each side has changed one view: {changed:?}");
        assert_eq!(merged.dropped_links.len(), 1);
    }
    Ok(())
}

// Random edits on three branches.

const NAMES: [&str; 3] = ["M1", "M2", "M3"];

/// A design, and what its records mean.
#[derive(Debug, Clone)]
struct State {
    db: Database,
    /// What each instance of the schematic is, by its identifier. Two have one token only if they are one instance.
    tokens: BTreeMap<InstanceId, u32>,
    /// The tokens that each cell of the layout may lead to: that of the instance it was placed for, and those of the
    /// instances that a merge had evidence for.
    meant: BTreeMap<InstanceId, BTreeSet<u32>>,
}

/// A saved state, and all that went before it.
#[derive(Debug, Clone)]
struct Commit {
    state: State,
    earlier: BTreeSet<usize>,
}

#[derive(Debug, Clone)]
struct Branch {
    now: State,
    /// The last commit.
    head: usize,
    /// The commits that were made in this branch.
    own: Vec<usize>,
    /// The states of the open session, for undo and redo.
    session: Vec<State>,
}

/// How often each thing has happened in all runs.
#[derive(Debug, Default)]
struct Seen {
    kept_with_its_schematic: usize,
    kept_by_the_placement: usize,
    kept_by_the_instance: usize,
    made_again: usize,
    dropped: [usize; 3],
    cleared: usize,
    undone: usize,
    numbers_moved: usize,
}

struct World<'s> {
    commits: Vec<Commit>,
    branches: Vec<Branch>,
    next_token: u32,
    seen: &'s mut Seen,
}

/// The master, the place and the parameters of an instance.
type Plain = (String, i64, Vec<(String, String)>);

fn plain(db: &Database, instance: &Instance) -> Plain {
    (db.cell(instance.master).unwrap().name.clone(), instance.transform.offset.x, instance.parameters.clone())
}

/// What a view holds without its numbers.
fn contents(db: &Database, view: ViewId) -> Vec<(String, Plain, bool)> {
    let instances = db.view(view).unwrap().instances.values();
    instances.map(|instance| (instance.name.clone(), plain(db, instance), instance.placed_for.is_some())).collect()
}

/// The instance that a placed cell leads to, by the definition.
fn target<'d>(db: &'d Database, placed: &Instance) -> Option<&'d Instance> {
    db.view(SCHEMATIC).unwrap().instances.get(&placed.placed_for?).filter(|instance| instance.name == placed.name)
}

impl State {
    /// Whether every record that is followed leads to an instance that it may lead to.
    fn is_right(&self) -> bool {
        self.db.view(LAYOUT).unwrap().instances.values().all(|placed| match self.db.layout_link(LAYOUT, placed.id).unwrap() {
            LayoutLink::To(to) => self.meant[&placed.id].contains(&self.tokens[&to]),
            LayoutLink::None | LayoutLink::Gone(_) => true,
        })
    }
}

/// One step: the branch, what to do, and three numbers that choose what it is done to.
type Step = (usize, u8, usize, usize, usize);

impl World<'_> {
    fn step(&mut self, (branch, what, a, b, c): Step) {
        let x = |number: usize| at(number as i64 % 2 * 10);
        let token = self.next_token;
        self.next_token += 1;
        let Branch { now, session, .. } = &mut self.branches[branch];
        let before = now.clone();
        let nth = |db: &Database, view: ViewId| {
            let instances = &db.view(view).unwrap().instances;
            instances.values().nth(a % instances.len().max(1)).cloned()
        };
        let (drawn, placed) = (nth(&now.db, SCHEMATIC), nth(&now.db, LAYOUT));
        match (what, drawn, placed) {
            (0..=4, ..) => {
                if let Ok(id) = now.db.place_instance(SCHEMATIC, [NMOS, PMOS][b % 2], NAMES[a % 3], x(c)) {
                    now.tokens.insert(id, token);
                }
            }
            (5..=6, Some(drawn), _) => drop(now.db.remove_instance(SCHEMATIC, drawn.id).unwrap()),
            (7, Some(drawn), _) => drop(now.db.set_parameter(SCHEMATIC, drawn.id, "w", ["1u", "2u"][b % 2]).unwrap()),
            (8, Some(drawn), _) => drop(now.db.move_instance(SCHEMATIC, drawn.id, x(b)).unwrap()),
            (9..=14, Some(drawn), _) => {
                if what > 12
                    && let Some(old) = by_name(&now.db, LAYOUT, &drawn.name).map(|placed| placed.id)
                {
                    now.db.remove_instance(LAYOUT, old).unwrap();
                }
                if let Ok(id) = now.db.place_for(LAYOUT, [DRAWN, WIDE][b % 4 / 3], drawn.id, x(c)) {
                    let meant = now.tokens[&drawn.id];
                    now.meant.insert(id, BTreeSet::from([meant]));
                }
            }
            (15, ..) => drop(now.db.place_instance(LAYOUT, DRAWN, NAMES[a % 3], x(c))),
            (16, _, Some(placed)) => drop(now.db.move_instance(LAYOUT, placed.id, x(b)).unwrap()),
            (17, _, Some(placed)) => drop(now.db.remove_instance(LAYOUT, placed.id).unwrap()),
            (18..=19, ..) if !session.is_empty() => {
                let mut earlier = session[b % session.len()].clone();
                now.db.restore(earlier.db.clone()).unwrap();
                earlier.db = now.db.clone();
                *now = earlier;
                self.seen.undone += 1;
            }
            (20, ..) => self.commit(branch),
            (21..=22, ..) => self.take_back(branch, b, c % 3 == 0),
            (23..=30, ..) => self.merge(branch, (branch + 1 + a % 2) % 3, [b, c].map(|side| if side % 2 == 0 { Side::Ours } else { Side::Theirs })),
            _ => {}
        }
        let Branch { now, session, .. } = &mut self.branches[branch];
        if now.db != before.db {
            session.push(before);
        }
        assert!(now.is_right(), "a cell leads to an instance that it was not placed for: {now:?}");
    }

    /// Save the branch and open it again.
    fn commit(&mut self, branch: usize) {
        let Branch { now, head, own, session } = &mut self.branches[branch];
        session.clear();
        now.db = Database::from_parts(now.db.to_parts()).unwrap();
        if self.commits[*head].state.db == now.db {
            return;
        }
        let earlier = self.commits[*head].earlier.iter().copied().chain([*head]).collect();
        *head = self.commits.len();
        own.push(*head);
        self.commits.push(Commit { state: now.clone(), earlier });
    }

    /// Let Git put `design.json` and the schematic of an earlier commit back, and leave the layout. The person can raise the
    /// counter, as a message of the merge says.
    fn take_back(&mut self, branch: usize, number: usize, raise: bool) {
        self.commit(branch);
        let Branch { now, own, .. } = &mut self.branches[branch];
        let earlier = &self.commits[own[number % own.len()]].state;
        let (mut parts, old) = (now.db.to_parts(), earlier.db.to_parts());
        parts.next_id = if raise { parts.next_id.max(old.next_id) } else { old.next_id };
        parts.revision = old.revision;
        let schematic = |view: &&CellView| view.id == SCHEMATIC;
        *parts.views.iter_mut().find(|view| view.id == SCHEMATIC).unwrap() = old.views.iter().find(schematic).unwrap().clone();
        // The layout can have objects that this counter has not handed out. Such a project does not open.
        let Ok(db) = Database::from_parts(parts) else { return };
        let links = |db: &Database| contents(db, LAYOUT).iter().filter(|(.., is_linked)| *is_linked).count();
        let cleared = links(&now.db) - links(&db);
        let mixed = State { db, tokens: earlier.tokens.clone(), meant: now.meant.clone() };
        // The one thing that is not closed (ADR 0010): the files that were put together give one number and one name to two
        // instances. That is so from the start, and nothing in the files shows it.
        if mixed.is_right() {
            self.seen.cleared += cleared;
            *now = mixed;
            self.commit(branch);
        }
    }

    /// Merge the last commit of `from` into `into`.
    fn merge(&mut self, into: usize, from: usize, sides: [Side; 2]) {
        self.commit(into);
        self.commit(from);
        let heads = [into, from].map(|branch| self.branches[branch].head);
        let earlier = heads.map(|head| &self.commits[head].earlier);
        if earlier[0].contains(&heads[1]) || heads[0] == heads[1] {
            return;
        }
        if earlier[1].contains(&heads[0]) {
            let theirs = self.branches[from].clone();
            let ours = &mut self.branches[into];
            (ours.now, ours.head) = (theirs.now, theirs.head);
            ours.own.push(theirs.head);
            ours.session.clear();
            return;
        }
        let base = self.commits[*earlier[0].intersection(earlier[1]).max().unwrap()].state.clone();
        for (number, branch) in [into, from].into_iter().enumerate() {
            // A branch that went back with Git, and one that has not changed the design. The person raises the counters.
            let mut parts = self.branches[branch].now.db.to_parts();
            parts.next_id = parts.next_id.max(base.db.next_id);
            parts.revision.0 = parts.revision.0.max(base.db.revision.0 + 1 + number as u64);
            self.branches[branch].now.db = Database::from_parts(parts).unwrap();
            self.commit(branch);
        }
        let [ours, theirs] = [into, from].map(|branch| self.branches[branch].now.clone());
        if ours.db == theirs.db {
            return;
        }
        let versions = Versions { base: &base.db, ours: &ours.db, theirs: &theirs.db };
        let sides = [(view("INV", ViewKind::Schematic), sides[0]), (layout("INV"), sides[1])];
        let mut take = BTreeMap::new();
        let merged = loop {
            match merge(versions, &take, [true; 2]).unwrap() {
                MergeOutcome::Merged(merged) => break *merged,
                MergeOutcome::Conflicts(conflicts) => {
                    for conflict in conflicts {
                        let MergeProblem::View(view) = conflict.problem else { panic!("{:?}", conflict.problem) };
                        let (_, side) = sides.iter().find(|(name, _)| *name == view).unwrap();
                        assert_eq!(take.insert(view, *side), None);
                    }
                }
            }
        };
        let state = self.check_merge(&base, &ours, &theirs, &take, merged);
        let head = self.commits.len();
        let earlier = [into, from].into_iter().flat_map(|branch| {
            let head = self.branches[branch].head;
            self.commits[head].earlier.iter().copied().chain([head]).collect::<Vec<_>>()
        });
        let earlier = earlier.collect();
        self.commits.push(Commit { state: state.clone(), earlier });
        let branch = &mut self.branches[into];
        (branch.now, branch.head) = (state, head);
        branch.own.push(head);
        branch.session.clear();
    }

    /// Compare a merge with the rules, which are written again here on the plain contents. Gives the result with what its
    /// records mean.
    fn check_merge(&mut self, base: &State, ours: &State, theirs: &State, take: &BTreeMap<ViewName, Side>, merged: Merged) -> State {
        let from = |view: ViewId, name: ViewName| {
            let [base, one, two] = [base, ours, theirs].map(|state| contents(&state.db, view));
            if one == two || two == base {
                Side::Ours
            } else if one == base {
                Side::Theirs
            } else {
                take[&name]
            }
        };
        let (x, y) = (from(LAYOUT, layout("INV")), from(SCHEMATIC, view("INV", ViewKind::Schematic)));
        let side = |side: Side| if side == Side::Ours { ours } else { theirs };
        let (of_layout, of_schematic, db) = (side(x), side(y), merged.database);
        assert_eq!((contents(&db, SCHEMATIC), db.next_id >= ours.db.next_id.max(theirs.db.next_id)), (contents(&of_schematic.db, SCHEMATIC), true));

        let instances = |db: &Database, view: ViewId| db.view(view).unwrap().instances.values().cloned().collect::<Vec<_>>();
        let tokens: BTreeMap<_, _> = instances(&db, SCHEMATIC)
            .iter()
            .map(|instance| (instance.id, of_schematic.tokens[&id_of(&of_schematic.db, SCHEMATIC, &instance.name)]))
            .collect();
        let (mut meant, mut lost) = (BTreeMap::new(), Vec::new());
        for (now, old) in instances(&db, LAYOUT).iter().zip(instances(&of_layout.db, LAYOUT)) {
            assert_eq!((&now.name, plain(&db, now)), (&old.name, plain(&of_layout.db, &old)));
            if old.placed_for.is_none() {
                assert_eq!(now.placed_for, None, "a merge records nothing");
                continue;
            }
            let mut tokens_of = of_layout.meant[&old.id].clone();
            let to = by_name(&db, SCHEMATIC, &old.name).map(|instance| instance.id);
            let old_target = target(&of_layout.db, &old);
            let shows = |side: Side, version: &State| {
                let other = by_name(&version.db, LAYOUT, &old.name).filter(|other| plain(&version.db, other) == plain(&of_layout.db, &old));
                let (Some(there), Some(meant)) =
                    (other.and_then(|other| target(&version.db, other)), by_name(&of_schematic.db, SCHEMATIC, &old.name))
                else {
                    return false;
                };
                side == y || plain(&version.db, there) == plain(&of_schematic.db, meant)
            };
            let same_placement = shows(y, of_schematic);
            let is_shown = shows(Side::Ours, ours) || shows(Side::Theirs, theirs);
            if (x, y) == (Side::Ours, Side::Ours) && (old_target.is_some() || !is_shown) {
                assert_eq!(now.placed_for, old.placed_for);
                self.seen.kept_with_its_schematic += usize::from(old_target.is_some());
                meant.insert(now.id, tokens_of);
                continue;
            }
            if is_shown {
                assert_eq!(now.placed_for, to, "{} has to stay", old.name);
                let to = to.unwrap();
                self.seen.numbers_moved += usize::from(old.placed_for != Some(to));
                if x == y && old_target.is_some() {
                    assert!(tokens_of.contains(&tokens[&to]));
                    self.seen.kept_with_its_schematic += 1;
                } else if x == y {
                    self.seen.made_again += 1;
                } else if same_placement {
                    self.seen.kept_by_the_placement += 1;
                } else {
                    self.seen.kept_by_the_instance += 1;
                }
                tokens_of.insert(tokens[&to]);
                meant.insert(now.id, tokens_of);
            } else {
                assert_eq!(now.placed_for, None, "nothing shows that {} is for this instance", old.name);
                let (why, count) = match (old_target, to) {
                    (None, _) => (LinkLoss::WasGone, 0),
                    (_, None) => (LinkLoss::NotThere, 1),
                    _ => (LinkLoss::Differs, 2),
                };
                self.seen.dropped[count] += 1;
                lost.push(DroppedLink { view: layout("INV"), placed: old.name.clone(), from: x, why });
            }
        }
        lost.sort_by(|a, b| a.placed.cmp(&b.placed));
        assert_eq!(merged.dropped_links, lost);
        State { db, tokens, meant }
    }
}

/// The most important property of a record: after any sequence of edits, undo, saving, loading, going back and merging, what is
/// followed is the instance that the cell was placed for, or one that a merge had evidence for.
#[test]
fn a_followed_link_leads_to_the_instance_that_was_meant() {
    let mut seen = Seen::default();
    let seen_here = std::cell::RefCell::new(&mut seen);
    let step = (0..3usize, 0..31u8, 0..12usize, 0..12usize, 0..12usize);
    let steps = (prop::collection::vec(step.clone(), 0..12), prop::collection::vec(step, 1..50));
    let mut runner = TestRunner::new(Config { source_file: Some(file!()), ..Config::with_cases(3000) });
    let result = runner.run(&steps, |(start, steps)| {
        let state = State { db: empty().unwrap(), tokens: BTreeMap::new(), meant: BTreeMap::new() };
        let first = Branch { now: state.clone(), head: 0, own: vec![0], session: vec![] };
        let mut seen = seen_here.borrow_mut();
        let commits = vec![Commit { state, earlier: BTreeSet::new() }];
        let mut world = World { commits, branches: vec![first], next_token: 0, seen: &mut seen };
        for (_, what, a, b, c) in start {
            if what < 20 {
                world.step((0, what, a, b, c));
            }
        }
        world.commit(0);
        let first = world.branches[0].clone();
        world.branches.resize(3, first);
        steps.into_iter().for_each(|step| world.step(step));
        Ok(())
    });
    if let Err(error) = result {
        panic!("{error}\n{runner}");
    }
    // These two are too rare here for a condition, and each has a test of its own.
    let rare = (seen.cleared, seen.made_again);
    let Seen { kept_with_its_schematic, kept_by_the_placement, kept_by_the_instance, dropped, undone, numbers_moved, .. } = seen;
    let counts = [&[kept_with_its_schematic, kept_by_the_placement, kept_by_the_instance, undone, numbers_moved], &dropped[..]].concat();
    assert!(counts.iter().all(|&count| count >= 5), "a case has hardly been tried: {counts:?} and {rare:?}");
}

/// The instance was drawn anew, and one side has recorded it again with the cell where it was. A layout does not differ by
/// what a record leads to, so the other side says nothing against it, whichever of the two is ours.
#[test]
fn a_record_that_one_side_has_made_again_is_kept() -> Result<()> {
    let base = edited(&placed_both()?, |db| {
        remove(db, SCHEMATIC, "M2")?;
        draw(db, "M2", 70).map(drop)
    })?;
    assert_eq!(followed(&base), ["M1"]);
    let record = |db: &mut Database| {
        remove(db, LAYOUT, "M2")?;
        place(db, "M2", 9)
    };
    let again = edited(&base, record)?;
    assert_eq!(followed(&again), ["M1", "M2"]);
    let elsewhere = edited(&base, |db| add_cell(db, "BUF", 1).map(drop))?;
    let wired = edited(&base, draw_wire)?;
    let changed = edited(&base, |db| set_width(db, "M1", "2u"))?;
    for other in [&elsewhere, &wired, &changed] {
        assert_links(&base, &again, other, &["M1", "M2"], &[]);
    }
    // The other side has drawn M2 once more, so the new record is for another instance.
    let redrawn = edited(&base, |db| {
        remove(db, SCHEMATIC, "M2")?;
        draw(db, "M2", 90).map(drop)
    })?;
    assert_eq!(links(&base, &again, &redrawn)?, (vec!["M1".to_owned()], vec![("M2".to_owned(), Side::Ours, LinkLoss::Differs)]));
    // With both views from ours, its own record goes on leading nowhere.
    assert_eq!(links(&base, &redrawn, &again)?, (vec!["M1".to_owned()], vec![]));
    Ok(())
}
