//! Random edits on two branches, merged and compared with a model that has names and plain lists and no identifiers. Its
//! rules are written again here, on that other form of a design.

use proptest::prelude::*;

use super::*;

const LIBRARIES: [&str; 2] = ["l", "m"];
const CELLS: [&str; 4] = ["A", "B", "C", "D"];
const KINDS: [ViewKind; 3] = [ViewKind::Schematic, ViewKind::Symbol, ViewKind::Layout];

/// What a view holds, in the order of the identifiers. Nets and cells are names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Contents {
    nets: Vec<String>,
    ports: Vec<(String, String)>,
    instances: Vec<(String, (String, String), i64)>,
    shapes: Vec<(i64, Option<String>)>,
}

type Views = BTreeMap<ViewKind, Contents>;
type Cells = BTreeMap<String, Views>;
/// The libraries, each with its flag.
type Plain = BTreeMap<String, (bool, Cells)>;

/// A design and what it must hold.
#[derive(Debug, Clone)]
struct Twin {
    db: Database,
    plain: Plain,
}

fn read(db: &Database) -> Result<Plain> {
    let mut plain = Plain::new();
    for library in db.libraries() {
        plain.insert(library.name.clone(), (library.read_only, Cells::new()));
    }
    for cell in db.cells() {
        plain.get_mut(&db.library(cell.library)?.name).unwrap().1.insert(cell.name.clone(), Views::new());
    }
    for view in db.views() {
        let net = |id: NetId| view.nets.get(&id).unwrap().name.clone();
        let mut contents = Contents {
            nets: view.nets.values().map(|net| net.name.clone()).collect(),
            ports: view.ports.values().map(|port| (port.name.clone(), net(port.net))).collect(),
            ..Contents::default()
        };
        for instance in view.instances.values() {
            let master = db.cell(instance.master)?;
            let master = (db.library(master.library)?.name.clone(), master.name.clone());
            contents.instances.push((instance.name.clone(), master, instance.transform.offset.x));
        }
        for shape in view.shapes.values() {
            let Geometry::Rect(rect) = &shape.geometry else { panic!("{shape:?}") };
            contents.shapes.push((rect.max.x, shape.net.map(net)));
        }
        let cell = db.cell(view.cell)?;
        plain.get_mut(&db.library(cell.library)?.name).unwrap().1.get_mut(&cell.name).unwrap().insert(view.kind, contents);
    }
    Ok(plain)
}

/// One edit: what to do, and numbers that choose what it is done to.
type Step = (u8, usize, usize, usize);

fn steps(most: usize) -> impl Strategy<Value = Vec<Step>> {
    prop::collection::vec((0..40u8, 0..64usize, 0..64usize, 0..64usize), 0..most)
}

/// Three cells with all kinds of view, each with a shape. The schematic of B places A.
fn populated() -> Twin {
    let mut twin = Twin { db: Database::new().unwrap(), plain: Plain::new() };
    twin.step((0, 0, 0, 0));
    for cell in 0..3 {
        twin.step((2, 0, cell, 0));
        (0..KINDS.len()).for_each(|kind| twin.step((8, 0, cell, kind)));
    }
    (0..9).for_each(|view| twin.step((12, view, 0, view)));
    twin.step((20, 3, 0, 0));
    twin
}

impl Twin {
    /// The view that a number stands for, with the place of its contents in the model.
    fn pick(&self, number: usize) -> Option<(ViewId, String, String, ViewKind)> {
        let names = |view: &CellView| {
            let cell = self.db.cell(view.cell).unwrap();
            (view.id, self.db.library(cell.library).unwrap().name.clone(), cell.name.clone(), view.kind)
        };
        let mut views: Vec<_> = self.db.views().map(names).collect();
        views.sort_by(|a, b| (&a.1, &a.2, a.3).cmp(&(&b.1, &b.2, b.3)));
        (!views.is_empty()).then(|| views.swap_remove(number % views.len()))
    }

    fn library(&self, name: &str) -> Option<LibraryId> {
        self.db.libraries().find(|library| library.name == name).map(|library| library.id)
    }

    /// Do one edit in both forms, or in none if the design refuses it, as with a cell that would contain itself.
    fn step(&mut self, (what, a, b, c): Step) {
        let library = LIBRARIES[a % LIBRARIES.len()];
        let name = CELLS[b % CELLS.len()];
        match what {
            0 => {
                if self.db.create_library(library).is_ok() {
                    self.plain.insert(library.into(), (false, Cells::new()));
                }
            }
            1..=3 => {
                if self.library(library).is_some_and(|library| self.db.create_cell(library, name).is_ok()) {
                    self.plain.get_mut(library).unwrap().1.insert(name.into(), Views::new());
                }
            }
            4 if c % 4 == 0 => {
                let flag = b.is_multiple_of(2);
                if self.library(library).is_some_and(|library| self.db.set_read_only(library, flag).is_ok()) {
                    self.plain.get_mut(library).unwrap().0 = flag;
                }
            }
            5..=7 => self.go_back(library, name),
            8..=10 => {
                let kind = KINDS[c % KINDS.len()];
                let cell = self.library(library).and_then(|library| self.db.find_cell(library, name).ok());
                if cell.is_some_and(|cell| self.db.add_view(cell, kind).is_ok()) {
                    self.plain.get_mut(library).unwrap().1.get_mut(name).unwrap().insert(kind, Contents::default());
                }
            }
            _ => self.edit_view(what, a, b, c),
        }
    }

    fn edit_view(&mut self, what: u8, a: usize, b: usize, c: usize) {
        let Some((view, library, cell, kind)) = self.pick(a) else { return };
        let ids = self.db.view(view).unwrap().clone();
        let contents = self.plain.get_mut(&library).unwrap().1.get_mut(&cell).unwrap().get_mut(&kind).unwrap();
        let at = |list: usize| if list == 0 { 0 } else { b % list };
        let (shape, instance) = (ids.shapes.keys().nth(at(ids.shapes.len())), ids.instances.keys().nth(at(ids.instances.len())));
        let net = ids.nets.keys().nth(at(ids.nets.len()));
        let width = c as i64 % 4 + 1;
        match (what, shape, instance, net) {
            (12..=15, ..) => {
                if self.db.insert_shape(view, LayerId(1), rect(width)).is_ok() {
                    contents.shapes.push((width, None));
                }
            }
            (16..=17, Some(&shape), ..) => {
                if self.db.set_shape_geometry(view, shape, rect(width)).is_ok() {
                    contents.shapes[at(ids.shapes.len())].0 = width;
                }
            }
            (18..=19, Some(&shape), ..) => {
                if self.db.remove_shape(view, shape).is_ok() {
                    contents.shapes.remove(at(ids.shapes.len()));
                }
            }
            (20..=23 | 32..=39, ..) => {
                let masters: Vec<_> = self.db.cells().map(|cell| (cell.id, cell.name.clone(), cell.library)).collect();
                let (master, cell, library) = &masters[b % masters.len()];
                let library = self.db.library(*library).unwrap().name.clone();
                let name = format!("X{}", c % 3);
                if self.db.place_instance(view, *master, &name, at_x(width)).is_ok() {
                    contents.instances.push((name, (library, cell.clone()), width));
                }
            }
            (24, _, Some(&instance), _) => {
                if self.db.remove_instance(view, instance).is_ok() {
                    contents.instances.remove(at(ids.instances.len()));
                }
            }
            (25, _, Some(&instance), _) => {
                if self.db.move_instance(view, instance, at_x(width)).is_ok() {
                    contents.instances[at(ids.instances.len())].2 = width;
                }
            }
            (26..=27, ..) => {
                let name = format!("n{}", c % 3);
                if self.db.create_net(view, &name).is_ok() {
                    contents.nets.push(name);
                }
            }
            (28..=29, .., Some(&net)) => {
                let name = format!("p{}", c % 3);
                if self.db.create_port(view, &name, net, PortDirection::Input).is_ok() {
                    contents.ports.push((name, contents.nets[at(ids.nets.len())].clone()));
                }
            }
            (30, ..) if !ids.ports.is_empty() => {
                let port = *ids.ports.keys().nth(at(ids.ports.len())).unwrap();
                if self.db.remove_port(view, port).is_ok() {
                    contents.ports.remove(at(ids.ports.len()));
                }
            }
            (31, Some(&shape), _, Some(&net)) => {
                let is_assigned = self.db.assign_net(view, shape, Some(net)).is_ok();
                if is_assigned {
                    contents.shapes[at(ids.shapes.len())].1 = Some(contents.nets[at(ids.nets.len())].clone());
                }
            }
            _ => {}
        }
    }

    /// Lose a cell that nothing places, as with an earlier commit.
    fn go_back(&mut self, library: &str, name: &str) {
        let Some(cell) = self.library(library).and_then(|library| self.db.find_cell(library, name).ok()) else { return };
        if self.db.views().any(|view| view.instances.values().any(|instance| instance.master == cell)) {
            return;
        }
        let mut parts = self.db.to_parts();
        parts.cells.retain(|other| other.id != cell);
        parts.views.retain(|view| view.cell != cell);
        parts.libraries.iter_mut().for_each(|library| library.cells.retain(|other| *other != cell));
        parts.revision.0 += 1;
        self.db = Database::from_parts(parts).unwrap();
        self.plain.get_mut(library).unwrap().1.remove(name);
    }

    /// Do all steps. Some take back everything since an earlier one, which brings objects back under their old identifiers.
    fn go_on(&mut self, steps: &[Step]) {
        let mut history = vec![self.clone()];
        for &step in steps {
            if step.0 == 11 {
                let earlier = &history[step.1 % history.len()];
                if self.db.restore(earlier.db.clone()).is_ok() {
                    self.plain = earlier.plain.clone();
                }
            } else {
                self.step(step);
            }
            history.push(self.clone());
        }
        assert_eq!(read(&self.db).unwrap(), self.plain, "the two forms of one design");
    }

    /// Another revision of the same design.
    fn touch(&mut self) {
        let mut parts = self.db.to_parts();
        parts.revision.0 += 1;
        self.db = Database::from_parts(parts).unwrap();
    }
}

fn at_x(x: i64) -> Transform {
    super::at(x)
}

/// The rule for one thing: whose version stays, or that both changed it.
fn one_of<T: PartialEq + Clone>(base: Option<&T>, ours: Option<&T>, theirs: Option<&T>) -> Option<Option<T>> {
    if ours == base || ours == theirs {
        Some(theirs.cloned())
    } else if theirs == base {
        Some(ours.cloned())
    } else {
        None
    }
}

fn cell_name(library: &str, cell: &str) -> CellName {
    CellName { library: library.into(), cell: cell.into() }
}

/// The side that no longer has something of base, if the other one still has it.
fn only_removed_by<T>(base: Option<&T>, ours: Option<&T>, theirs: Option<&T>) -> Option<Side> {
    match (base, ours, theirs) {
        (Some(_), None, Some(_)) => Some(Side::Ours),
        (Some(_), Some(_), None) => Some(Side::Theirs),
        _ => None,
    }
}

/// Every name that one of the maps has.
fn all_names<'m, K: Ord, V: 'm>(maps: [Option<&'m BTreeMap<K, V>>; 3]) -> BTreeSet<&'m K> {
    maps.into_iter().flatten().flat_map(BTreeMap::keys).collect()
}

/// The merged design, and what stops the merge apart from loops.
fn model_merge(versions: [&Plain; 3], take: &BTreeMap<ViewName, Side>) -> (Plain, Vec<MergeProblem>) {
    let [base, ours, theirs] = versions;
    let (mut merged, mut of_libraries, mut of_cells) = (Plain::new(), vec![], vec![]);
    let mut of_views: BTreeMap<ViewName, Vec<MergeProblem>> = BTreeMap::new();
    for library in all_names(versions.map(Some)) {
        let [b, o, t] = [base.get(library), ours.get(library), theirs.get(library)];
        if let Some(by) = only_removed_by(b, o, t) {
            if o.or(t) != b {
                of_libraries.push(MergeProblem::Removed { place: Place::Library(library.as_str().into()), by });
            }
            continue;
        }
        if o.is_none() && t.is_none() {
            continue;
        }
        let flags = [b, o, t].map(|library| library.map(|(flag, _)| *flag));
        let flag = one_of(flags[0].as_ref(), flags[1].as_ref(), flags[2].as_ref()).unwrap_or_else(|| {
            of_libraries.push(MergeProblem::ReadOnly { library: library.as_str().into() });
            flags[1]
        });
        let mut cells = Cells::new();
        let lists = [b, o, t].map(|library| library.map(|(_, cells)| cells));
        for cell in all_names(lists) {
            let [b, o, t] = lists.map(|cells| cells.and_then(|cells| cells.get(cell)));
            let name = cell_name(library, cell);
            if let Some(by) = only_removed_by(b, o, t) {
                if o.or(t) != b {
                    of_cells.push(MergeProblem::Removed { place: Place::Cell(name), by });
                }
                continue;
            }
            if o.is_none() && t.is_none() {
                continue;
            }
            let mut views = Views::new();
            for &kind in all_names([b, o, t]) {
                let [b, o, t] = [b, o, t].map(|views| views.and_then(|views| views.get(&kind)));
                let name = ViewName { cell: name.clone(), kind };
                let chosen = one_of(b, o, t).or_else(|| match (o, t, take.get(&name)) {
                    (Some(ours), Some(_), Some(Side::Ours)) => Some(Some(ours.clone())),
                    (Some(_), Some(theirs), Some(Side::Theirs)) => Some(Some(theirs.clone())),
                    _ => None,
                });
                match chosen {
                    Some(Some(contents)) => drop(views.insert(kind, contents)),
                    Some(None) => {}
                    None => {
                        let problem = match only_removed_by(b, o, t) {
                            Some(by) => MergeProblem::Removed { place: Place::View(name.clone()), by },
                            None => MergeProblem::View(name.clone()),
                        };
                        of_views.entry(name).or_default().push(problem);
                    }
                }
            }
            cells.insert(cell.clone(), views);
        }
        merged.insert(library.clone(), (flag.unwrap(), cells));
    }
    let has = |plain: &Plain, (library, cell): &(String, String)| plain.get(library).is_some_and(|(_, cells)| cells.contains_key(cell));
    for (library, (_, cells)) in &merged {
        for (cell, views) in cells {
            for (&kind, contents) in views {
                for (instance, master, _) in &contents.instances {
                    if !has(&merged, master) && has(base, master) {
                        let view = ViewName { cell: cell_name(library, cell), kind };
                        let by = if has(ours, master) { Side::Theirs } else { Side::Ours };
                        let master = cell_name(&master.0, &master.1);
                        let problem = MergeProblem::PlacesRemoved { view: view.clone(), instance: instance.clone(), master, by };
                        of_views.entry(view).or_default().push(problem);
                    }
                }
            }
        }
    }
    (merged, [of_libraries, of_cells, of_views.into_values().flatten().collect()].concat())
}

fn views_of<'p>(plain: &'p Plain, library: &str, cell: &str) -> Option<&'p Views> {
    plain.get(library)?.1.get(cell)
}

/// Whether a cell holds itself at some depth.
fn is_loop(plain: &Plain, start: &(String, String)) -> bool {
    let (mut seen, mut next) = (BTreeSet::new(), vec![start.clone()]);
    while let Some((library, cell)) = next.pop() {
        for (_, master, _) in views_of(plain, &library, &cell).into_iter().flat_map(BTreeMap::values).flat_map(|contents| &contents.instances) {
            if master == start {
                return true;
            }
            if seen.insert(master.clone()) {
                next.push(master.clone());
            }
        }
    }
    false
}

/// Whether a design without loops has a cell exactly as another one, with all that it places.
fn is_known(plain: &Plain, side: &Plain, library: &str, cell: &str) -> bool {
    let views = views_of(plain, library, cell);
    views == views_of(side, library, cell)
        && views.into_iter().flat_map(BTreeMap::values).flat_map(|contents| &contents.instances).all(|(_, (l, c), _)| is_known(plain, side, l, c))
}

fn every_cell(plain: &Plain) -> impl Iterator<Item = (&String, &String)> {
    plain.iter().flat_map(|(library, (_, cells))| cells.keys().map(move |cell| (library, cell)))
}

fn model_check_again(merged: &Plain, versions: [&Plain; 3]) -> Vec<CheckAgain> {
    let mut found = Vec::new();
    for (library, cell) in every_cell(merged) {
        if versions[1..].iter().any(|side| is_known(merged, side, library, cell)) {
            continue;
        }
        let schematic = |plain: &Plain| views_of(plain, library, cell).and_then(|views| views.get(&ViewKind::Schematic)).cloned();
        let placed = schematic(merged).unwrap_or_default().instances;
        let masters: BTreeSet<_> = placed.into_iter().map(|(_, master, _)| master).collect();
        let redrawn = masters.into_iter().filter(|(l, c)| {
            let symbol = |plain: &Plain| views_of(plain, l, c).and_then(|views| views.get(&ViewKind::Symbol)).cloned();
            !versions.iter().any(|version| schematic(version) == schematic(merged) && symbol(version) == symbol(merged))
        });
        found.push(CheckAgain { cell: cell_name(library, cell), redrawn: redrawn.map(|(l, c)| cell_name(&l, &c)).collect() });
    }
    found
}

/// What one side did, as text without an order.
fn model_changes(side: Side, base: &Plain, here: &Plain, take: &BTreeMap<ViewName, Side>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut add = |place: Place, before: bool, after: bool| {
        let change = [[Change::Added; 2], [Change::Removed, Change::Changed]][usize::from(before)][usize::from(after)];
        found.insert(format!("{:?}", (side, place, change)));
    };
    for library in all_names([Some(base), Some(here), None]) {
        let (before, after) = (base.get(library), here.get(library));
        if before.map(|library| library.0) != after.map(|library| library.0) {
            add(Place::Library(library.as_str().into()), before.is_some(), after.is_some());
        }
        let (Some((_, before)), Some((_, after))) = (before, after) else { continue };
        for cell in all_names([Some(before), Some(after), None]) {
            let (Some(before), Some(after)) = (before.get(cell), after.get(cell)) else {
                add(Place::Cell(cell_name(library, cell)), before.contains_key(cell), after.contains_key(cell));
                continue;
            };
            for &kind in all_names([Some(before), Some(after), None]) {
                let name = ViewName { cell: cell_name(library, cell), kind };
                if before.get(&kind) != after.get(&kind) && take.get(&name).is_none_or(|taken| *taken == side) {
                    add(Place::View(name), before.contains_key(&kind), after.contains_key(&kind));
                }
            }
        }
    }
    found
}

/// The identifiers of a design by what they stand for: names, and a position in a list of a view.
fn numbers_by_name(db: &Database) -> BTreeMap<(CellName, Option<ViewKind>, u8, usize), u64> {
    let mut found = BTreeMap::new();
    for library in db.libraries() {
        found.insert((cell_name(&library.name, ""), None, 0, 0), library.id.0);
        for &id in &library.cells {
            let cell = db.cell(id).unwrap();
            let name = cell_name(&library.name, &cell.name);
            found.insert((name.clone(), None, 0, 0), id.0);
            for &id in &cell.views {
                let view = db.view(id).unwrap();
                found.insert((name.clone(), Some(view.kind), 0, 0), id.0);
                for (list, ids) in (1..).zip(identifiers(view)) {
                    for (position, id) in ids.into_iter().enumerate() {
                        found.insert((name.clone(), Some(view.kind), list, position), id);
                    }
                }
            }
        }
    }
    found
}

/// Check one merge against the model. Gives the result, or none if something else than a view stops it.
fn check_merge(base: &Twin, ours: &Twin, theirs: &Twin, choices: &[bool]) -> Option<Twin> {
    let versions = Versions { base: &base.db, ours: &ours.db, theirs: &theirs.db };
    let plains = [&base.plain, &ours.plain, &theirs.plain];
    let mut take = BTreeMap::new();
    let (merged, plain) = loop {
        let (plain, problems) = model_merge(plains, &take);
        match merge(versions, &take, [true; 2]).unwrap() {
            MergeOutcome::Conflicts(conflicts) if problems.is_empty() => {
                let [MergeConflict { problem: MergeProblem::Cycle { placements }, files }] = &conflicts[..] else { panic!("{conflicts:?}") };
                assert_eq!(placements.len(), files.len());
                // Each one places the cell that has the next one.
                for (index, (view, instance)) in placements.iter().enumerate() {
                    let ViewName { cell: CellName { library, cell }, kind } = view;
                    let contents = &views_of(&plain, library, cell).unwrap()[kind];
                    let (_, master, _) = contents.instances.iter().find(|(name, ..)| name == instance).unwrap();
                    let next = &placements[(index + 1) % placements.len()].0.cell;
                    assert_eq!(&cell_name(&master.0, &master.1), next);
                }
                return None;
            }
            MergeOutcome::Conflicts(conflicts) => {
                let found: Vec<_> = conflicts.into_iter().map(|conflict| conflict.problem).collect();
                assert_eq!(found, problems);
                let views = found.iter().filter_map(|problem| if let MergeProblem::View(view) = problem { Some(view.clone()) } else { None });
                let chosen = views.zip(choices.iter().cycle()).map(|(view, &ours)| (view, if ours { Side::Ours } else { Side::Theirs }));
                let before = take.len();
                take.extend(chosen);
                if take.len() == before {
                    return None;
                }
            }
            MergeOutcome::Merged(merged) => {
                assert_eq!(problems, []);
                break (merged, plain);
            }
        }
    };

    let db = &merged.database;
    assert_eq!(read(db).unwrap(), plain);
    assert!(every_cell(&plain).all(|(library, cell)| !is_loop(&plain, &(library.clone(), cell.clone()))));
    assert_eq!(&Database::from_parts(db.to_parts()).unwrap(), db);
    assert_eq!(db.revision.0, ours.db.revision.0.max(theirs.db.revision.0) + 1);
    assert_eq!(merged.check_again, model_check_again(&plain, plains));
    let side_changes = |side, here| model_changes(side, plains[0], here, &take);
    let changes: BTreeSet<_> = side_changes(Side::Ours, plains[1]).into_iter().chain(side_changes(Side::Theirs, plains[2])).collect();
    assert_eq!(merged.changes.iter().map(|change| format!("{change:?}")).collect::<BTreeSet<_>>(), changes);
    assert!(merged.changes.is_sorted_by_key(|(side, _, change)| (*side, *change != Change::Removed)));
    assert_eq!(merged.left_out.iter().map(|(side, view)| (view.clone(), side.other())).collect::<BTreeMap<_, _>>(), take);

    // Ours keeps its identifiers: all of what it is as before, and those of a cell and a view also with other contents.
    let (now, old, theirs_ids) = (numbers_by_name(db), numbers_by_name(&ours.db), numbers_by_name(&theirs.db));
    let same_as = |side: &Plain, (name, kind): (&CellName, &Option<ViewKind>)| {
        let views = |plain| kind.and_then(|kind| views_of(plain, &name.library, &name.cell)?.get(&kind));
        views(side) == views(&plain)
    };
    for (at @ (name, kind, list, _), id) in &now {
        if let Some(old) = old.get(at).filter(|_| *list == 0 || same_as(plains[1], (name, kind))) {
            assert_eq!(id, old, "{at:?}");
        }
        // The report says where each object of theirs went.
        if let Some(&theirs) = theirs_ids.get(at).filter(|_| *list == 0 || same_as(plains[2], (name, kind))) {
            let run = merged.renumbered.iter().find(|run| (run.theirs..run.theirs + run.count).contains(&theirs));
            assert_eq!(*id, run.map_or(theirs, |run| run.merged + (theirs - run.theirs)), "{at:?}");
        }
    }
    let first = ours.db.next_id.max(theirs.db.next_id);
    let new = now.values().filter(|&&id| id >= first).count() as u64;
    assert_eq!(db.next_id, first + new, "no identifier is skipped");

    // With the sides exchanged, the same comes out apart from identifiers.
    let exchanged = take.iter().map(|(view, side)| (view.clone(), side.other())).collect();
    let MergeOutcome::Merged(other) = merge(Versions { base: &base.db, ours: &theirs.db, theirs: &ours.db }, &exchanged, [true; 2]).unwrap() else {
        panic!("only one order can be merged")
    };
    assert_eq!((read(&other.database).unwrap(), &other.check_again), (plain.clone(), &merged.check_again));
    Some(Twin { db: merged.database, plain })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// Two branches go on, are merged, and go on again, with either of them as ours.
    #[test]
    fn merges_give_what_the_rules_say(
        start in steps(12),
        rounds in prop::collection::vec((steps(8), steps(8), prop::collection::vec(any::<bool>(), 1..4), any::<bool>()), 1..4),
    ) {
        let mut base = populated();
        base.go_on(&start);
        let (mut ours, mut theirs) = (base.clone(), base.clone());
        for (of_ours, of_theirs, choices, exchange) in rounds {
            ours.go_on(&of_ours);
            theirs.go_on(&of_theirs);
            for side in [&mut ours, &mut theirs] {
                if side.db.revision <= base.db.revision {
                    side.touch();
                }
            }
            if ours.db == theirs.db {
                theirs.touch();
            }
            let Some(merged) = check_merge(&base, &ours, &theirs, &choices) else { break };
            // The branch that was merged goes on from its own last commit, which the two have in common now.
            (base, ours) = (theirs.clone(), merged);
            if exchange {
                (ours, theirs) = (theirs, ours);
            }
        }
    }
}
