//! Merging project folders as Git leaves them (ADR 0008). The design is the example of that record: library 1 `analog`
//! with ONE = 2 (layout 3, shape 4), TWO = 5 (layout 6, shape 7) and TOP = 8 (layout 9 with instances 10 and 11).

use siliconcraft_storage::faults::during_saves;

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const V3: ViewId = ViewId(3);
const V6: ViewId = ViewId(6);
const V9: ViewId = ViewId(9);

fn rect(x0: i64, x1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x0, y: 0 }, max: Point { x: x1, y: 5 } })
}

fn label(text: &str) -> Geometry {
    Geometry::Label { at: Point { x: 1, y: 1 }, text: text.into() }
}

fn example() -> Result<Database> {
    let mut db = Database::new()?;
    let library = db.create_library("analog")?;
    for (cell, width) in [("ONE", 10), ("TWO", 20)] {
        let cell = db.create_cell(library, cell)?;
        let view = db.add_view(cell, ViewKind::Layout)?;
        db.insert_shape(view, LayerId(1), rect(0, width))?;
    }
    let top = db.create_cell(library, "TOP")?;
    db.add_view(top, ViewKind::Layout)?;
    db.place_instance(V9, CellId(2), "X1", Transform::default())?;
    db.place_instance(V9, CellId(5), "X2", Transform::default())?;
    Ok(db)
}

type Edit = fn(&mut Database) -> Result<()>;

const LABEL_ONE: Edit = |db| db.insert_shape(V3, LayerId(1), label("a")).map(drop);
const LABEL_TWO: Edit = |db| db.insert_shape(V6, LayerId(1), label("b")).map(drop);

/// Three versions of a project and the folder that Git merged, in one folder of a repository each.
struct Versions {
    scratch: Scratch,
    base: Database,
    ours: Database,
    theirs: Database,
}

impl Versions {
    /// The project folder has what ours has, with the files of theirs that `git merge` adds or replaces: those that ours has
    /// as in base. That is what Git does with the attributes of a new project.
    fn new(
        ours: impl Fn(&mut Database) -> Result<()>,
        theirs: impl Fn(&mut Database) -> Result<()>,
    ) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let base = example()?;
        let edited = |edit: &dyn Fn(&mut Database) -> Result<()>| -> Result<Database> {
            let mut db = base.clone();
            edit(&mut db)?;
            Ok(db)
        };
        let here = Self { scratch: Scratch::new()?, ours: edited(&ours)?, theirs: edited(&theirs)?, base };
        for (name, design) in [("base", &here.base), ("ours", &here.ours), ("theirs", &here.theirs), ("amplifier", &here.ours)] {
            storage::create(&here.dir(name), &manifest("Amplifier"))?;
            storage::save(&here.dir(name), design)?;
        }
        let [base, ours, theirs] = ["base", "ours", "theirs"].map(|name| snapshot(&here.dir(name)));
        for (path, bytes) in &theirs {
            if base.get(path) == ours.get(path) {
                here.write("amplifier", path, bytes)?;
            }
        }
        Ok(here)
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.scratch.0.join(name)
    }

    fn write(&self, version: &str, path: &str, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
        let path = self.dir(version).join(path);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)
    }

    fn request(&self) -> MergeRequest {
        let dir = |name| self.dir(name);
        MergeRequest { project: dir("amplifier"), base: dir("base"), ours: dir("ours"), theirs: dir("theirs"), take: vec![], replace: false }
    }

    fn merged(&self) -> Result<Merged> {
        match merge_projects(&self.request())? {
            ProjectMerge::Saved { merged, .. } | ProjectMerge::SavedBefore { merged, .. } => Ok(*merged),
            ProjectMerge::Stopped(conflicts) => panic!("{conflicts:?}"),
        }
    }

    /// The reason for a refusal, which leaves every file as it is.
    fn refused(&self, request: &MergeRequest) -> String {
        let before = snapshot(&self.scratch.0);
        let reason = match merge_projects(request) {
            Err(Refusal::Invalid { reason, .. } | Refusal::Unsupported { reason, .. } | Refusal::Io { reason, .. }) => reason,
            other => panic!("{other:?}"),
        };
        assert_eq!(snapshot(&self.scratch.0), before);
        reason
    }

    fn conflicts(&self, request: &MergeRequest) -> Result<Vec<FileConflict>> {
        let before = snapshot(&self.scratch.0);
        let ProjectMerge::Stopped(conflicts) = merge_projects(request)? else { panic!("no conflict") };
        assert_eq!(snapshot(&self.scratch.0), before);
        Ok(conflicts)
    }
}

fn manifest(name: &str) -> ProjectManifest {
    ProjectManifest { name: name.into(), schema_version: SCHEMA_VERSION, created_with: "siliconcraft test".into() }
}

/// Merge although the project folder has something that no version has. Everything that it had is in the copy.
fn replaced(request: MergeRequest) -> Result<Merged> {
    let before = snapshot(&request.project);
    let request = MergeRequest { replace: true, ..request };
    let ProjectMerge::Saved { merged, kept: Some(kept), later_work: Some(_) } = merge_projects(&request)? else { panic!("nothing was replaced") };
    assert_eq!(design_files(&request.project.join(kept)), before.into_iter().filter(|(path, _)| is_design_file(path)).collect());
    Ok(*merged)
}

/// Every file under a folder with its bytes.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let (mut found, mut folders) = (BTreeMap::new(), vec![dir.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/"), fs::read(&path).unwrap());
            }
        }
    }
    found
}

fn is_design_file(path: &str) -> bool {
    let folders = ["libraries/", "layouts/", "schematics/", "views/"];
    path == "design.json" || (path.ends_with(".json") && folders.iter().any(|folder| path.starts_with(folder)))
}

fn design_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    snapshot(dir).into_iter().filter(|(path, _)| is_design_file(path)).collect()
}

/// Every file of a project except for the copies that merges have made.
fn files_of(project: &Path) -> BTreeMap<String, Vec<u8>> {
    snapshot(project).into_iter().filter(|(path, _)| !path.starts_with("before-merge-")).collect()
}

fn layout_of(cell: &str) -> ViewName {
    ViewName { cell: CellName { library: "analog".into(), cell: cell.into() }, kind: ViewKind::Layout }
}

fn opened(dir: &Path) -> Result<Database> {
    storage::load(dir).map(|(_, design)| design)
}

/// The text of a file has nothing that version 0.1.0 does not know, so this text is written here and not computed.
#[test]
fn a_merge_that_git_calls_clean_opens_afterwards() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let project = versions.dir("amplifier");
    let others = [
        ("notes.md", &b"by hand\r\n"[..]),
        ("testbenches/tb.cir", b"* a testbench"),
        (".gitattributes", b"/design.json -merge\n"),
        ("layouts/notes.txt", b"about a layout"),
    ];
    for (path, bytes) in others {
        versions.write("amplifier", path, bytes)?;
    }
    let before = snapshot(&project);
    let refused = opened(&project).unwrap_err().to_string();
    assert!(refused.contains("identifier 12 is used twice") && refused.contains("siliconcraft-cli merge --help"), "{refused}");

    let merged = versions.merged()?;
    assert_eq!((opened(&project)?, merged.database.next_id(), merged.database.revision()?), (merged.database.clone(), 14, Revision(13)));
    assert_eq!(merged.renumbered, [IdRun { theirs: 12, count: 1, merged: 13 }]);
    let after = files_of(&project);
    let changed: Vec<_> = after.iter().filter(|(path, bytes)| before.get(*path) != Some(bytes)).map(|(path, _)| path.as_str()).collect();
    assert_eq!((changed, after.len()), (vec!["design.json", "layouts/V6.json"], before.len()));
    assert_eq!(after["design.json"], b"{\n  \"format\": \"siliconcraft-design/1\",\n  \"next_id\": 14,\n  \"revision\": 13\n}\n");
    let expected = r#"{
  "id": 6,
  "cell": 5,
  "kind": "layout",
  "shapes": [
    {
      "id": 7,
      "layer": 1,
      "geometry": {
        "rect": {
          "min": {
            "x": 0,
            "y": 0
          },
          "max": {
            "x": 20,
            "y": 5
          }
        }
      },
      "net": null
    },
    {
      "id": 13,
      "layer": 1,
      "geometry": {
        "label": {
          "at": {
            "x": 1,
            "y": 1
          },
          "text": "b"
        }
      },
      "net": null
    }
  ],
  "instances": [],
  "nets": [],
  "ports": []
}
"#;
    assert_eq!(String::from_utf8(after["layouts/V6.json"].clone())?, expected);

    // What was there before is in a project beside the design files, which Git ignores.
    let copy = snapshot(&project.join("before-merge-1"));
    let mut expected: BTreeMap<_, _> = before
        .iter()
        .filter(|(path, _)| is_design_file(path) || *path == "project.toml")
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect();
    assert!(copy.get(".gitignore").is_some_and(|text| text.ends_with(b"\n*\n")));
    expected.insert(".gitignore".into(), copy[".gitignore"].clone());
    assert_eq!(copy, expected);

    // Once more, and saved by a session, it stays the same to the byte. The answer is another one, because the folders of the
    // versions can be those of an earlier merge.
    let all = snapshot(&project);
    let kept = Some("before-merge-1".to_owned());
    assert_eq!(merge_projects(&versions.request())?, ProjectMerge::SavedBefore { merged: Box::new(merged), kept });
    Session::open(&project)?.save()?;
    assert_eq!(snapshot(&project), all);
    Ok(())
}

#[test]
fn files_of_theirs_that_got_other_names_are_removed() -> TestResult {
    let versions = Versions::new(LABEL_ONE, |db| db.add_view(CellId(5), ViewKind::Schematic).map(drop))?;
    let project = versions.dir("amplifier");
    assert!(project.join("schematics/V12.json").is_file());
    versions.merged()?;
    let files = snapshot(&project);
    let schematics: Vec<_> = files.keys().filter(|path| path.starts_with("schematics/")).collect();
    assert_eq!(schematics, ["schematics/V13.json"]);
    Ok(())
}

/// Git for Windows can check out the versions with other line ends, and a design file with conflict marks does not open.
#[test]
fn line_ends_and_conflict_marks_do_not_matter() -> TestResult {
    let versions = Versions::new(LABEL_ONE, |db| {
        LABEL_TWO(db)?;
        LABEL_TWO(db)
    })?;
    let marked = "{\n  \"format\": \"siliconcraft-design/1\",\n<<<<<<< HEAD\n  \"next_id\": 13,\n  \"revision\": 12\n=======\n  \
                  \"next_id\": 14,\n  \"revision\": 13\n>>>>>>> feature\n}\n";
    versions.write("amplifier", "design.json", marked)?;
    let expected = versions.merged()?;
    assert_eq!(expected.renumbered, [IdRun { theirs: 12, count: 2, merged: 14 }]);
    let files = files_of(&versions.dir("amplifier"));

    for version in ["base", "ours", "theirs"] {
        for (path, bytes) in snapshot(&versions.dir(version)) {
            versions.write(version, &path, String::from_utf8(bytes)?.replace('\n', "\r\n"))?;
        }
    }
    versions.write("amplifier", "design.json", marked.replace('\n', "\r\n"))?;
    assert_eq!(versions.merged()?, expected);
    assert_eq!(files_of(&versions.dir("amplifier")), files);
    // The marks are in the copies, each with its line ends.
    for (copy, text) in [("before-merge-1", marked.to_owned()), ("before-merge-2", marked.replace('\n', "\r\n"))] {
        assert_eq!(fs::read_to_string(versions.dir("amplifier").join(copy).join("design.json"))?, text);
    }
    Ok(())
}

/// Without the attributes, Git joins the two rectangles to one that nobody drew, and the project opens. Both sides changed
/// one view, so the merge finds it.
#[test]
fn a_mixture_that_git_made_is_a_conflict() -> TestResult {
    let versions = Versions::new(
        |db| db.set_shape_geometry(V3, ShapeId(4), rect(-20, 10)).map(drop),
        |db| db.set_shape_geometry(V3, ShapeId(4), rect(0, 90)).map(drop),
    )?;
    let mut mixed = versions.ours.clone();
    mixed.set_shape_geometry(V3, ShapeId(4), rect(-20, 90))?;
    let text = snapshot(&{
        storage::create(&versions.dir("mixed"), &manifest("Amplifier"))?;
        storage::save(&versions.dir("mixed"), &mixed)?;
        versions.dir("mixed")
    });
    versions.write("amplifier", "layouts/V3.json", &text["layouts/V3.json"])?;
    assert_eq!(opened(&versions.dir("amplifier"))?.view(V3)?, mixed.view(V3)?);

    let files = [Version::Base, Version::Ours, Version::Theirs].map(|version| (version, "layouts/V3.json".to_owned())).to_vec();
    assert_eq!(versions.conflicts(&versions.request())?, [FileConflict { problem: MergeProblem::View(layout_of("ONE")), files }]);
    // Nothing tells the mixture from somebody's later work, so the person gives it up.
    for (side, whole) in [(Side::Ours, &versions.ours), (Side::Theirs, &versions.theirs)] {
        let project = versions.dir(&format!("{side}-taken"));
        storage::create(&project, &manifest("Amplifier"))?;
        storage::save(&project, &mixed)?;
        let request = MergeRequest { project: project.clone(), take: vec![("layouts\\V3.json".into(), side)], ..versions.request() };
        assert!(versions.refused(&request).contains("or Git joined two changes of it"));
        let merged = replaced(request.clone())?;
        let geometry = |db: &Database| db.view(V3).map(|view| view.shapes.values().map(|shape| shape.geometry.clone()).collect::<Vec<_>>());
        assert_eq!(geometry(&opened(&project)?)?, geometry(whole)?);
        let other = if side == Side::Ours { Side::Theirs } else { Side::Ours };
        assert_eq!(merged.left_out, [(other, layout_of("ONE"))]);
        let files = snapshot(&project);
        assert!(matches!(merge_projects(&request)?, ProjectMerge::SavedBefore { merged: again, .. } if *again == merged));
        assert_eq!(snapshot(&project), files);
        // The person changes their mind. This run did not make the design that is there, so it says that it was saved since.
        let request = MergeRequest { take: vec![("layouts/V3.json".into(), other)], ..request };
        assert!(versions.refused(&request).contains("So it was saved again after the merge"));
        replaced(request)?;
        let whole = if other == Side::Ours { &versions.ours } else { &versions.theirs };
        assert_eq!(geometry(&opened(&project)?)?, geometry(whole)?);
    }
    Ok(())
}

#[test]
fn a_file_to_take_must_be_one_that_a_conflict_names() -> TestResult {
    let move_shape: Edit = |db| db.set_shape_geometry(V3, ShapeId(4), rect(0, 90)).map(drop);
    let versions = Versions::new(LABEL_ONE, move_shape)?;
    let ours = |path: &str| (path.to_owned(), Side::Ours);
    for (take, expected) in [
        (vec![ours("layouts/V3.json"), ours("layouts\\V3.json")], "layouts/V3.json is given twice. Take the version of one side"),
        (vec![ours("layouts/V3.json"), ("layouts/V3.json".into(), Side::Theirs)], "layouts/V3.json is given twice."),
        (vec![ours("layouts/V4.json")], "\"layouts/V4.json\" is no view of ours in "),
        (vec![ours("libraries/L1.json")], "\"libraries/L1.json\" is no view of ours in "),
        (vec![ours("layouts/V6.json")], "the layout of cell \"TWO\" in library \"analog\" was not changed in two ways"),
    ] {
        let reason = versions.refused(&MergeRequest { take, ..versions.request() });
        assert!(reason.starts_with(expected), "{reason}");
    }
    Ok(())
}

#[test]
fn later_work_in_the_project_folder_is_not_replaced() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let project = versions.dir("amplifier");
    // It was open before the merge. So its next save would bring back an old design.
    let mut session = Session::open(&versions.dir("ours"))?;
    session.dir = project.clone();
    versions.merged()?;
    let (all, merged) = (snapshot(&project), files_of(&project));
    session.execute(transaction(versions.ours.revision()?, vec![create_library("late")]))?;
    assert!(matches!(session.save(), Err(Refusal::Conflict { .. })));
    assert_eq!(snapshot(&project), all);

    let mut session = Session::open(&project)?;
    let base = session.database()?.revision()?;
    let edit = Command::AddShape { view: V9, layer: LayerId(1), geometry: rect(0, 1) };
    session.execute(transaction(base, vec![edit]))?;
    session.save()?;
    let reason = versions.refused(&versions.request());
    let expected =
        format!("the project in {} has the layout of cell \"TOP\" in library \"analog\" as in none of the three versions.", project.display());
    assert!(reason.starts_with(&expected) && reason.contains("add --replace. The merge then keeps it in another folder"), "{reason}");
    // The person does that, and still has the edit.
    let edited = session.database()?.clone();
    replaced(versions.request())?;
    assert_eq!((files_of(&project), opened(&project.join("before-merge-2"))?), (merged.clone(), edited));

    for (command, expected) in [
        (create_library("late"), "has library \"late\" as in none"),
        (Command::CreateCell { library: LibraryId(1), name: "NEW".into() }, "has cell \"NEW\" in library \"analog\" as in none"),
    ] {
        let mut session = Session::open(&project)?;
        session.execute(transaction(session.database()?.revision()?, vec![command]))?;
        session.save()?;
        let reason = versions.refused(&versions.request());
        assert!(reason.contains(expected), "{reason}");
        replaced(versions.request())?;
        assert_eq!(files_of(&project), merged);
    }
    Ok(())
}

/// The person gives up what the message names, and has to know of all of it.
#[test]
fn later_work_is_named_with_all_that_it_changed() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let project = versions.dir("amplifier");
    versions.merged()?;
    let mut design = opened(&project)?;
    design.insert_shape(V3, LayerId(1), rect(0, 3))?;
    design.insert_shape(V9, LayerId(1), rect(0, 3))?;
    design.create_library(&"l".repeat(100_000))?;
    storage::save(&project, &design)?;
    let reason = versions.refused(&versions.request());
    let named = |first: &str, more: &str| {
        format!(
            "has {first} as in none of the three versions. It was edited after the Git merge, or Git joined two changes of it. The same holds for {more}. "
        )
    };
    let library = format!("library \"{}\"...", "l".repeat(60));
    let views = "the layout of cell \"ONE\" in library \"analog\", the layout of cell \"TOP\" in library \"analog\"";
    assert!(reason.contains(&named(&library, views)) && reason.contains("add --replace"), "{reason}");

    // The first 20 are enough to see that the folder is not what Git has left.
    (0..18).try_for_each(|n| design.create_cell(LibraryId(1), &format!("N{n:02}")).map(drop))?;
    storage::save(&project, &design)?;
    let reason = versions.refused(&versions.request());
    assert!(reason.contains(", the layout of cell \"ONE\" in library \"analog\" and 1 more. "), "{reason}");
    let ProjectMerge::Saved { later_work: Some(found), .. } = merge_projects(&MergeRequest { replace: true, ..versions.request() })? else {
        panic!("nothing was replaced")
    };
    assert!(reason.starts_with(&format!("{found}. ")), "{found}");

    // A name can get eight times as long in a message. What to do comes at the end, and a program can show only so much.
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let mut design = opened(&versions.dir("ours"))?;
    let names = (0..30).map(|n| "e\u{301}".repeat(35) + &n.to_string());
    names.into_iter().try_for_each(|name| design.create_cell(LibraryId(1), &name).map(drop))?;
    storage::save(&versions.dir("amplifier"), &design)?;
    let reason = versions.refused(&versions.request());
    let more = reason.split_once(" more. If the folder of a version").and_then(|(names, _)| names.rsplit_once(" and ")).ok_or("no number")?.1;
    let named = reason.matches("cell \"e").count();
    assert!(reason.len() < 3500 + versions.dir("amplifier").as_os_str().len() && named > 5, "{} bytes and {named} names", reason.len());
    assert_eq!(more.parse::<usize>()? + named, 30);
    Ok(())
}

/// Both sides make a cell. Git keeps the library of ours and takes TWO from theirs, where cell 12 is INV. Here it is BUF. The
/// design opens if ours has removed the shape whose identifier the placement has, and TWO places a cell that nobody put there.
#[test]
fn a_view_of_theirs_beside_the_library_of_ours_is_no_later_work() -> TestResult {
    fn add_cell(db: &mut Database, name: &str) -> Result<ViewId> {
        let cell = db.create_cell(LibraryId(1), name)?;
        let view = db.add_view(cell, ViewKind::Layout)?;
        db.insert_shape(view, LayerId(1), rect(0, 7))?;
        Ok(view)
    }
    let versions = Versions::new(
        |db| {
            let view = add_cell(db, "BUF")?;
            let shape = db.insert_shape(view, LayerId(1), rect(0, 8))?;
            db.remove_shape(view, shape).map(drop)
        },
        |db| add_cell(db, "INV").and_then(|_| db.place_instance(V6, CellId(12), "X1", Transform::default())).map(drop),
    )?;
    let place = |design: &Database| design.view(V6)?.instances.values().map(|x| Ok(design.cell(x.master)?.name.clone())).collect::<Result<Vec<_>>>();
    assert_eq!(place(&opened(&versions.dir("amplifier"))?)?, ["BUF"]);
    versions.merged()?;
    assert_eq!(place(&opened(&versions.dir("amplifier"))?)?, ["INV"]);
    Ok(())
}

/// A person takes one version of a view, draws the other change again as the help says, and runs the same command once more.
#[test]
fn work_on_a_view_that_was_taken_is_not_replaced() -> TestResult {
    let versions = Versions::new(LABEL_ONE, |db| db.set_shape_geometry(V3, ShapeId(4), rect(0, 90)).map(drop))?;
    let project = versions.dir("amplifier");
    let request = MergeRequest { take: vec![("layouts/V3.json".into(), Side::Ours)], ..versions.request() };
    assert!(matches!(merge_projects(&request)?, ProjectMerge::Saved { later_work: None, .. }));
    let mut design = opened(&project)?;
    design.set_shape_geometry(V3, ShapeId(4), rect(0, 90))?;
    storage::save(&project, &design)?;
    let reason = versions.refused(&request);
    assert!(reason.contains("has the layout of cell \"ONE\" in library \"analog\" as in none of the three versions."), "{reason}");
    Ok(())
}

/// A check after the merge fails, and the person puts a shape back to where base had it.
#[test]
fn a_change_that_was_taken_back_after_the_merge_is_not_made_again() -> TestResult {
    let versions = Versions::new(LABEL_ONE, |db| db.set_shape_geometry(V6, ShapeId(7), rect(0, 90)).map(drop))?;
    let project = versions.dir("amplifier");
    versions.merged()?;
    let mut design = opened(&project)?;
    design.set_shape_geometry(V6, ShapeId(7), rect(0, 20))?;
    storage::save(&project, &design)?;
    let reason = versions.refused(&versions.request());
    let expected = "is at revision 14, and Git leaves it at that of ours, 12, or of theirs, 12. So it was saved again after the merge, or ";
    assert!(reason.contains(expected), "{reason}");
    Ok(())
}

/// The second merge of a branch in a project without the attributes for Git. TWO has other identifiers in ours since the first
/// merge, and Git adds the new lines of theirs to it. That is the version of theirs, although no file has these identifiers.
#[test]
fn a_view_that_git_joined_right_is_no_later_work() -> TestResult {
    let first = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let ours = first.merged()?.database;
    let mut theirs = first.theirs.clone();
    let removed = theirs.insert_shape(V6, LayerId(1), rect(0, 1))?;
    theirs.remove_shape(V6, removed)?;
    theirs.insert_shape(V6, LayerId(1), rect(0, 7))?;
    let mut joined = ours.clone();
    joined.insert_shape(V6, LayerId(1), rect(0, 7))?;
    for (name, design) in [("base2", &first.theirs), ("ours2", &ours), ("theirs2", &theirs), ("joined", &joined)] {
        storage::create(&first.dir(name), &manifest("Amplifier"))?;
        storage::save(&first.dir(name), design)?;
    }
    first.write("amplifier", "layouts/V6.json", &snapshot(&first.dir("joined"))["layouts/V6.json"])?;
    first.write("amplifier", "design.json", "{\n<<<<<<< HEAD\n")?;
    let request = MergeRequest { base: first.dir("base2"), ours: first.dir("ours2"), theirs: first.dir("theirs2"), ..first.request() };
    let ProjectMerge::Saved { merged, .. } = merge_projects(&request)? else { panic!("a conflict") };
    assert_eq!(merged.database.view(V6)?.shapes.len(), 3);
    Ok(())
}

/// The copies are those of an earlier merge, because git worktree add makes no folder that exists. The branches went on, and
/// Git has merged them again to a design that does not open.
#[test]
fn copies_of_an_earlier_merge_do_not_replace_what_git_merged_since() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let project = versions.dir("amplifier");
    let mut ours = versions.merged()?.database;
    ours.insert_shape(V3, LayerId(1), rect(0, 7))?;
    let mut theirs = versions.theirs.clone();
    let cell = theirs.create_cell(LibraryId(1), "INV")?;
    theirs.place_instance(V9, cell, "X3", Transform::default())?;
    storage::create(&versions.dir("later"), &manifest("Amplifier"))?;
    storage::save(&versions.dir("later"), &theirs)?;
    storage::save(&project, &ours)?;
    for path in ["layouts/V9.json", "libraries/L1.json"] {
        versions.write("amplifier", path, &snapshot(&versions.dir("later"))[path])?;
    }
    assert!(opened(&project).is_err());
    let reason = versions.refused(&versions.request());
    assert!(reason.contains("has cell \"INV\" in library \"analog\" as in none of the three versions."), "{reason}");
    assert!(reason.contains("such as one left from an earlier merge"), "{reason}");
    // Each file shows it on its own.
    for (path, expected) in [
        ("libraries/L1.json", "has cell \"INV\" in library \"analog\" as in none"),
        ("layouts/V3.json", "has the layout of cell \"ONE\" in library \"analog\" as in none"),
        ("layouts/V9.json", "has the layout of cell \"TOP\" in library \"analog\" as in none"),
    ] {
        assert!(opened(&project).is_err());
        let reason = versions.refused(&versions.request());
        assert!(reason.contains(expected), "{reason}");
        versions.write("amplifier", path, &snapshot(&versions.dir("base"))[path])?;
    }
    // What is left opens, and its revision shows it.
    assert_eq!(opened(&project)?.revision()?, ours.revision()?);
    assert!(versions.refused(&versions.request()).contains("So it was saved again after the merge, or Git has merged other versions."));
    Ok(())
}

/// Git calls the merge clean and the project opens, so the person goes on before the command runs. Every view is in some
/// version, and the project is at the revision that the merged design gets.
#[test]
fn an_edit_between_the_git_merge_and_the_command_is_not_undone() -> TestResult {
    let widen_one: Edit = |db| db.set_shape_geometry(V3, ShapeId(4), rect(0, 90)).map(drop);
    let widen_both: Edit = |db| {
        db.set_shape_geometry(V3, ShapeId(4), rect(0, 80))?;
        db.set_shape_geometry(V6, ShapeId(7), rect(0, 80)).map(drop)
    };
    let widen_two: Edit = |db| db.set_shape_geometry(V6, ShapeId(7), rect(0, 80)).map(drop);
    // In the second case both sides changed ONE, and the person takes a version of it.
    for (theirs, take, back) in [
        (widen_two, vec![], (V3, ShapeId(4), rect(0, 10))),
        (widen_both, vec![("layouts/V3.json".to_owned(), Side::Ours)], (V6, ShapeId(7), rect(0, 20))),
    ] {
        let versions = Versions::new(widen_one, theirs)?;
        let project = versions.dir("amplifier");
        let mut design = opened(&project)?;
        while design.revision()? < versions.theirs.revision()? {
            design.set_shape_geometry(back.0, back.1, rect(0, 1))?;
        }
        design.set_shape_geometry(back.0, back.1, back.2)?;
        storage::save(&project, &design)?;
        let reason = versions.refused(&MergeRequest { take, ..versions.request() });
        assert!(reason.contains(&format!("is at revision {}, and Git", versions.theirs.revision()?.0 + 1)), "{reason}");
    }
    Ok(())
}

/// Git stops, and the person overlooks it and works on until the project is at the revision of theirs, with the changed view as
/// it was in base. Nothing in the folder shows that, so the merge makes the change again. The work is in the copy.
#[test]
fn work_that_looks_like_a_version_is_in_the_copy() -> TestResult {
    let versions = Versions::new(
        |db| db.set_shape_geometry(V3, ShapeId(4), rect(0, 90)).map(drop),
        |db| (91..94).try_for_each(|x| db.set_shape_geometry(V6, ShapeId(7), rect(0, x)).map(drop)),
    )?;
    let project = versions.dir("amplifier");
    let mut design = opened(&project)?;
    design.set_shape_geometry(V3, ShapeId(4), rect(0, 50))?;
    design.set_shape_geometry(V3, ShapeId(4), rect(0, 10))?;
    storage::save(&project, &design)?;
    assert_eq!((versions.ours.revision()?, design.revision()?), (Revision(12), versions.theirs.revision()?));
    let ProjectMerge::Saved { merged, kept, later_work } = merge_projects(&versions.request())? else { panic!("a conflict") };
    assert_eq!((merged.database.view(V3)?, later_work), (versions.ours.view(V3)?, None));
    assert_eq!(opened(&project.join(kept.ok_or("no copy")?))?, design);
    Ok(())
}

/// The message says to raise the revision in the copy. The one in the project folder stays where Git has left it.
#[test]
fn a_branch_that_went_back_with_git_can_be_merged() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let design = |revision: u64| format!("{{\"format\": \"siliconcraft-design/1\", \"next_id\": 13, \"revision\": {revision}}}");
    versions.write("ours", "design.json", design(9))?;
    versions.write("amplifier", "design.json", design(9))?;
    assert!(versions.refused(&versions.request()).contains("raise revision and next_id in the design.json of this folder"));
    versions.write("ours", "design.json", design(12))?;
    assert_eq!(versions.merged()?.database.revision()?, Revision(13));
    Ok(())
}

/// Two edits that are each right make a loop. The person removes one placement in a copy, as the help says. The project folder
/// still has the file of theirs as it was, so it has to be replaced.
#[test]
fn a_loop_is_solved_in_a_copy() -> TestResult {
    let place = |view, cell| move |db: &mut Database| db.place_instance(view, cell, "X9", Transform::default()).map(drop);
    let versions = Versions::new(place(V3, CellId(5)), place(V6, CellId(2)))?;
    let conflicts = versions.conflicts(&versions.request())?;
    assert!(matches!(&conflicts[..], [FileConflict { problem: MergeProblem::Cycle { .. }, .. }]), "{conflicts:?}");
    let mut theirs = versions.theirs.clone();
    theirs.remove_instance(V6, InstanceId(12))?;
    storage::save(&versions.dir("theirs"), &theirs)?;
    assert!(versions.refused(&versions.request()).contains("add --replace"));
    let design = replaced(versions.request())?.database;
    assert_eq!((design.view(V3)?.instances.len(), design.view(V6)?.instances.len()), (1, 0));
    Ok(())
}

/// The copies are those of an earlier merge. In a project without the attributes for Git, both sides have changed one view
/// since, so only the files with marks show that something is new.
#[test]
fn conflict_marks_of_a_later_merge_are_not_replaced_by_an_earlier_result() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    versions.merged()?;
    let marked = "{\n  \"format\": \"siliconcraft-design/1\",\n<<<<<<< HEAD\n  \"next_id\": 15,\n  \"revision\": 14\n=======\n  \
                  \"next_id\": 14,\n  \"revision\": 13\n>>>>>>> feature\n}\n";
    versions.write("amplifier", "design.json", marked)?;
    versions.write("amplifier", "layouts/V3.json", "{\n<<<<<<< HEAD\n")?;
    let reason = versions.refused(&versions.request());
    assert!(reason.contains("such as one left from an earlier merge"), "{reason}");
    Ok(())
}

#[test]
fn a_save_that_fails_leaves_the_old_files_or_the_merged_design() -> TestResult {
    for is_open in [false, true] {
        let (mut failed, mut saved) = (0, 0);
        for stop in 0.. {
            // The folder opens if Git has only the files of ours in it, as after a merge that stopped.
            let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
            let project = versions.dir("amplifier");
            if is_open {
                storage::save(&project, &versions.ours)?;
            }
            let before = snapshot(&project);
            let steps = AtomicUsize::new(0);
            let stop_there = move |_: &str| {
                if steps.fetch_add(1, Ordering::Relaxed) >= stop { Err(Refusal::io("test", "simulated failure")) } else { Ok(()) }
            };
            let result = during_saves(stop_there, || versions.merged());
            let now = snapshot(&project);
            // Another run finishes the work, whatever is there.
            let merged = versions.merged()?;
            assert_eq!(opened(&project)?, merged.database, "{is_open} {stop}");
            // Whichever run has replaced them, the files from before are there.
            let designs = before.iter().filter(|(path, _)| is_design_file(path)).map(|(path, bytes)| (path.clone(), bytes.clone()));
            assert_eq!(design_files(&project.join("before-merge-1")), designs.collect(), "{is_open} {stop}");
            if result.is_ok() {
                break;
            }
            // Before the commit all files are as they were. After it, a session that opens the project gets the merged design.
            let copy = versions.dir("copy");
            now.iter().try_for_each(|(path, bytes)| versions.write("copy", path, bytes))?;
            if now == before {
                failed += 1;
            } else {
                saved += 1;
                assert_eq!(opened(&copy)?, merged.database, "{is_open} {stop}");
                // The person who sees only this message has to learn where the files are that were replaced.
                assert!(result.is_err_and(|refusal| refusal.to_string().contains("before-merge-1")), "{is_open} {stop}");
            }
        }
        assert!(failed > 0 && saved > 0, "{failed} {saved}");
    }
    Ok(())
}

/// The text of a lock, as in `technology.lock`.
fn lock(version: u32) -> String {
    format!("name = \"sky130\"\nversion = \"{version}\"\nsha256 = \"{}\"\n", "ab".repeat(32))
}

#[test]
fn the_technology_lock_follows_the_side_that_changed_it() -> TestResult {
    let names = ["base", "ours", "theirs", "amplifier"];
    let with_locks = |locks: [Option<u32>; 4]| -> std::result::Result<Versions, Box<dyn std::error::Error>> {
        let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
        for (name, version) in names.into_iter().zip(locks) {
            if let Some(version) = version {
                versions.write(name, storage::TECHNOLOGY_LOCK, lock(version))?;
            }
        }
        Ok(versions)
    };
    let cells = |merged: &Merged| merged.check_again.iter().map(|check| check.cell.cell.to_string()).collect::<Vec<_>>();
    for (locks, unknown) in [
        ([None, None, None, None], &["TOP"][..]),
        ([Some(1); 4], &["TOP"]),
        ([None, Some(1), Some(1), Some(1)], &["TOP"]),
        ([Some(1), Some(1), None, None], &["ONE", "TOP"]),
        ([Some(1), Some(2), Some(1), Some(2)], &["TOP", "TWO"]),
        ([Some(1), Some(1), Some(2), Some(2)], &["ONE", "TOP"]),
    ] {
        let versions = with_locks(locks)?;
        let merged = versions.merged()?;
        assert_eq!(cells(&merged), unknown, "{locks:?}");
        let text = fs::read_to_string(versions.dir("amplifier").join(storage::TECHNOLOGY_LOCK)).ok();
        assert_eq!(text, locks[3].map(lock));
    }
    // One version with other contents is another package, and the hash can be written in capitals.
    let versions = with_locks([Some(1); 4])?;
    versions.write("theirs", storage::TECHNOLOGY_LOCK, lock(1).replace("abab", "ABAB"))?;
    versions.merged()?;
    let versions = with_locks([Some(1); 4])?;
    versions.write("theirs", storage::TECHNOLOGY_LOCK, lock(1).replace("abab", "cdcd"))?;
    let reason = versions.refused(&versions.request());
    let named = |hash: &str| format!("has \"sky130\" version \"1\" with SHA-256 {}", hash.repeat(32));
    assert!(reason.contains(&format!(" {}, but the merged one {}. Copy technology.lock from ", named("ab"), named("cd"))), "{reason}");
    for (locks, expected) in [
        ([None, Some(1), Some(1), None], "has no PDK package, but the merged one has \"sky130\" version \"1\" with SHA-256 abab"),
        ([Some(1), Some(1), None, Some(1)], "but the merged one has no PDK package. Remove technology.lock from it and run this again"),
        ([Some(1), Some(1), Some(2), Some(1)], "has \"sky130\" version \"2\" with SHA-256 abab"),
        (
            [Some(1), Some(2), Some(3), Some(2)],
            "both sides changed the technology of the project: ours has \"sky130\" version \"2\" with SHA-256 abab",
        ),
        ([Some(1), Some(2), None, Some(2)], "and theirs has no PDK package."),
        ([None, Some(1), Some(2), Some(1)], "both sides changed the technology of the project: ours has \"sky130\" version \"1\""),
        ([None, Some(1), None, Some(1)], ", and theirs in "),
        ([None, None, Some(1), Some(1)], ", and ours in "),
    ] {
        let versions = with_locks(locks)?;
        let reason = versions.refused(&versions.request());
        assert!(reason.contains(expected), "{locks:?}: {reason}");
    }
    // The way on that the first of these names.
    let versions = with_locks([None, Some(1), Some(1), None])?;
    fs::copy(versions.dir("ours").join(storage::TECHNOLOGY_LOCK), versions.dir("amplifier").join(storage::TECHNOLOGY_LOCK))?;
    versions.merged()?;
    Ok(())
}

/// One branch adds the package with the command for it, and Git puts the lock into the project folder without a conflict. What
/// the other branch has drawn since was never compared with it, and no command could make it fit after the merge.
#[test]
fn a_package_of_one_branch_is_compared_with_the_design_of_the_other() -> TestResult {
    let schematic = |name: &'static str| {
        move |db: &mut Database| {
            let cell = db.create_cell(LibraryId(1), name)?;
            db.add_view(cell, ViewKind::Schematic).map(drop)
        }
    };
    let layer = |layer| move |db: &mut Database| db.insert_shape(V6, LayerId(layer), rect(0, 100)).map(drop);
    // What the other branch has drawn, why it does not fit, and which branch has the package. That one can have drawn something
    // too, or it has only added the package.
    type Case<'a> = (&'a dyn Fn(&mut Database) -> Result<()>, Option<&'a str>, &'a str, bool);
    let cases: [Case<'_>; 6] = [
        (&layer(2), None, "ours", true),
        (&schematic("BIAS"), None, "theirs", true),
        (&layer(2), None, "theirs", false),
        (&layer(99), Some("layer 99 in cell \"TWO\""), "theirs", true),
        (&schematic("nmos_core"), Some("cell \"nmos_core\" of library \"analog\""), "ours", true),
        (&layer(99), Some("layer 99 in cell \"TWO\""), "ours", false),
    ];
    for (drawn, problem, with, draws_too) in cases {
        let adds = |db: &mut Database| if draws_too { LABEL_ONE(db) } else { Ok(()) };
        let versions = if with == "ours" { Versions::new(adds, drawn)? } else { Versions::new(drawn, adds)? };
        let without = if with == "ours" { "theirs" } else { "ours" };
        let package = versions.dir("package");
        write_documented_pdk(&package)?;
        Session::open(&versions.dir(with))?.add_package(&package)?.ok_or("it had one")?;
        let lock = snapshot(&versions.dir(with))[storage::TECHNOLOGY_LOCK].clone();
        versions.write("amplifier", storage::TECHNOLOGY_LOCK, &lock)?;

        let reason = versions.refused(&versions.request());
        let folder = versions.dir(without);
        let start = format!("{with} in {} has the PDK package \"example\" version \"1.0.0\", and {without} in ", versions.dir(with).display());
        let end = format!("siliconcraft-cli add-package {} --pdk <package folder>", folder.display());
        assert!(reason.starts_with(&start) && reason.ends_with(&end), "{reason}");
        let added = Session::open(&folder)?.add_package(&package);
        if let Some(problem) = problem {
            assert!(matches!(&added, Err(Refusal::Invalid { reason, .. }) if reason.contains(problem)), "{added:?}");
            assert_eq!(versions.refused(&versions.request()), reason);
            continue;
        }
        added?.ok_or("it had one")?;
        if !draws_too {
            // The design that Git has left is that of the other branch, and it fits.
            assert!(versions.refused(&versions.request()).ends_with("hold the same design, so there is nothing to merge"));
            continue;
        }
        let merged = versions.merged()?;
        let mut session = Session::open_with_pdk(&versions.dir("amplifier"), &package)?;
        assert_eq!(*session.database()?, merged.database);
        assert!(session.add_package(&package)?.is_none());
        assert_eq!(snapshot(&versions.dir("amplifier"))["before-merge-1/technology.lock"], lock);
    }
    // A branch that has drawn nothing has nothing to compare, so nobody is asked to add a package to it.
    let idle: Edit = |_| Ok(());
    for (with, [ours, theirs]) in [("ours", [LABEL_ONE, idle]), ("theirs", [idle, LABEL_ONE])] {
        let versions = Versions::new(ours, theirs)?;
        write_documented_pdk(&versions.dir("package"))?;
        Session::open(&versions.dir(with))?.add_package(&versions.dir("package"))?.ok_or("it had one")?;
        let reason = versions.refused(&versions.request());
        assert!(reason.ends_with("hold the same design, so there is nothing to merge"), "{reason}");
    }
    Ok(())
}

/// Both branches add a package. If it is the same one, each has been compared with it. Two can't be merged, whatever Git makes
/// of the two locks.
#[test]
fn packages_that_both_branches_added_must_be_one() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let package = versions.dir("package");
    write_documented_pdk(&package)?;
    for name in ["ours", "theirs"] {
        Session::open(&versions.dir(name))?.add_package(&package)?.ok_or("it had one")?;
    }
    let lock = snapshot(&versions.dir("ours"))[storage::TECHNOLOGY_LOCK].clone();
    versions.write("amplifier", storage::TECHNOLOGY_LOCK, &lock)?;
    assert_eq!(versions.merged()?.check_again.len(), 1);

    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let newer = versions.dir("newer");
    write_documented_pdk(&newer)?;
    let text = fs::read_to_string(newer.join("pdk.toml"))?;
    fs::write(newer.join("pdk.toml"), text.replace("version = \"1.0.0\"", "version = \"1.1.0\""))?;
    Session::open(&versions.dir("ours"))?.add_package(&package)?.ok_or("it had one")?;
    Session::open(&versions.dir("theirs"))?.add_package(&newer)?.ok_or("it had one")?;
    versions.write("amplifier", storage::TECHNOLOGY_LOCK, &lock)?;
    let reason = versions.refused(&versions.request());
    let expected = "both sides changed the technology of the project: ours has \"example\" version \"1.0.0\" with SHA-256 ";
    assert!(reason.starts_with(expected) && reason.contains(", and theirs has \"example\" version \"1.1.0\""), "{reason}");
    Ok(())
}

#[test]
fn folders_that_are_not_versions_of_one_project_are_refused() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    let request = versions.request();
    let named = |version: &str, folder: &str| format!("{version} in {}", versions.dir(folder).display());
    let starts = |request: &MergeRequest, expected: &str| {
        let reason = versions.refused(request);
        assert!(reason.starts_with(expected), "{reason}");
        reason
    };
    let same = MergeRequest { theirs: request.ours.join("..").join("ours"), ..request.clone() };
    starts(&same, &format!("{} and theirs in ", named("ours", "ours")));
    starts(&MergeRequest { ours: request.project.clone(), ..request.clone() }, &named("the project", "amplifier"));
    starts(&MergeRequest { base: versions.dir("missing"), ..request.clone() }, &format!("{}: ", named("the base", "missing")));
    // Two of them exchanged.
    let exchanged = MergeRequest { base: request.ours.clone(), ours: request.base.clone(), ..request.clone() };
    let reason = starts(&exchanged, &format!("{} is at revision 11 with next_id 12, and {} at", named("ours", "base"), named("the base", "ours")));
    assert!(reason.contains("two of the folders are exchanged"));
    // A branch that did not go on.
    storage::create(&versions.dir("copy"), &manifest("Amplifier"))?;
    storage::save(&versions.dir("copy"), &versions.base)?;
    let idle = MergeRequest { theirs: versions.dir("copy"), ..request.clone() };
    starts(&idle, &format!("{} and {} hold the same design, so there is nothing to merge", named("theirs", "copy"), named("the base", "base")));

    storage::create(&versions.dir("other"), &manifest("Filter"))?;
    let other = MergeRequest { theirs: versions.dir("other"), ..request.clone() };
    let expected = format!("{} is named \"Amplifier\", and {} is named \"Filter\"", named("the project", "amplifier"), named("theirs", "other"));
    starts(&other, &expected);

    // A version without a project, one of a later schema, and one that does not open.
    fs::create_dir(versions.dir("empty"))?;
    let reason = starts(&MergeRequest { base: versions.dir("empty"), ..request.clone() }, &named("the base", "empty"));
    assert!(reason.contains("is not a SiliconCraft project"), "{reason}");
    versions.write("other", storage::PROJECT_FILE, "name = \"Amplifier\"\nschema_version = 2\ncreated_with = \"x\"\n")?;
    assert!(starts(&other, &named("theirs", "other")).contains("made by a newer SiliconCraft"));
    versions.write("other", storage::PROJECT_FILE, "name = \"Amplifier\"\nschema_version = 1\ncreated_with = \"x\"\n")?;
    versions.write("other", "layouts/V3.json", "{")?;
    assert!(starts(&other, &format!("{}: layouts/V3.json: ", named("theirs", "other"))).contains("EOF"));
    // Git left marks in the manifest of the project.
    versions.write("amplifier", storage::PROJECT_FILE, "name = \"Amplifier\"\n<<<<<<< HEAD\n")?;
    let reason = starts(&request, &format!("{}: ", named("the project", "amplifier")));
    assert!(reason.contains("has the marks of a Git conflict from line 2 on"), "{reason}");
    Ok(())
}

/// A design file of another format is not damage from a merge, so it is not replaced.
#[test]
fn only_a_design_that_a_merge_can_have_broken_is_replaced() -> TestResult {
    let versions = Versions::new(LABEL_ONE, LABEL_TWO)?;
    versions.write("amplifier", "design.json", "{\"format\": \"siliconcraft-design/2\", \"next_id\": 1, \"revision\": 1}")?;
    let reason = versions.refused(&versions.request());
    assert!(reason.contains("design.json is in format \"siliconcraft-design/2\""), "{reason}");
    Ok(())
}
