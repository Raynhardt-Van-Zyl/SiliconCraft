//! Project folders as Git 2.55 leaves them after merging two branches (ADR 0008). Both branches started from
//! library 1 `analog` with ONE = 2 (layout 3, shape 4) and TWO = 5 (layout 6, shape 7), next_id 8, revision 7.

use siliconcraft_database::merge::DocumentId;

use super::*;

const HINT: &str = " If Git merged two branches of this project, that can be the cause, also when it reported no conflict. Each branch still has its \
                    own design, and siliconcraft-cli merge --help says how to combine them.";

fn label(text: &str) -> Geometry {
    Geometry::Label { at: Point { x: 1, y: 1 }, text: text.into() }
}

fn base() -> Result<Database> {
    let mut db = Database::new()?;
    let library = db.create_library("analog")?;
    for (name, width) in [("ONE", 10), ("TWO", 20)] {
        let cell = db.create_cell(library, name)?;
        let view = db.add_view(cell, ViewKind::Layout)?;
        db.insert_shape(view, LayerId(1), rect(width, 5))?;
    }
    assert_eq!((db.next_id(), db.revision()?), (8, Revision(7)));
    Ok(db)
}

/// Base with a label in one of the views.
fn with_label(view: ViewId, text: &str) -> Result<Database> {
    let mut db = base()?;
    db.insert_shape(view, LayerId(1), label(text))?;
    Ok(db)
}

/// A project folder with these documents.
fn folder_with(files: &BTreeMap<String, Vec<u8>>) -> Result<Scratch> {
    let dir = Scratch::new();
    create(dir.path(), &manifest())?;
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| folder::io_error("test", &path, e))?;
        fs::write(&path, bytes).map_err(|e| folder::io_error("test", &path, e))?;
    }
    Ok(dir)
}

fn refused(files: &BTreeMap<String, Vec<u8>>) -> Result<String> {
    match load(folder_with(files)?.path()) {
        Err(Refusal::Invalid { what: "storage::load", reason }) => Ok(reason),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_merge_that_git_calls_clean_is_refused_with_the_way_on() -> Result<()> {
    // Each branch labelled another cell. Both files are new versions of one side only, and design.json is the same in both.
    let mut files = texts(&with_label(ViewId(3), "a")?)?;
    files.insert("layouts/V6.json".into(), texts(&with_label(ViewId(6), "b")?)?.remove("layouts/V6.json").unwrap());
    let expected = format!(
        "the saved design is inconsistent: identifier 8 is used twice, by a shape in layout view 3 of cell \"ONE\" in library \"analog\" and by a \
         shape in layout view 6 of cell \"TWO\" in library \"analog\".{HINT}"
    );
    assert_eq!(refused(&files)?, expected);
    Ok(())
}

/// The lines that Git writes for a part that both sides changed.
fn conflict(ours: &str, theirs: &str, line_end: &str) -> String {
    format!("<<<<<<< HEAD\n{ours}\n=======\n{theirs}\n>>>>>>> feature\n").replace('\n', line_end)
}

#[test]
fn a_design_file_with_conflict_marks_is_refused_with_the_way_on() -> Result<()> {
    let to_do = "Don't edit design files to solve it: siliconcraft-cli merge --help says how to combine both versions.";
    for line_end in ["\n", "\r\n"] {
        let mut files = texts(&with_label(ViewId(3), "a")?)?;
        let counters = conflict("  \"next_id\": 9,\n  \"revision\": 8", "  \"next_id\": 10,\n  \"revision\": 9", line_end);
        let design = format!("{{{line_end}  \"format\": \"siliconcraft-design/1\",{line_end}{counters}}}{line_end}");
        files.insert("design.json".into(), design.into_bytes());
        assert_eq!(refused(&files)?, format!("design.json has the marks of a Git conflict from line 3 on. {to_do}"));

        let ours = texts(&with_label(ViewId(3), "a")?)?;
        let text = String::from_utf8(ours["layouts/V3.json"].clone()).unwrap().replace('\n', line_end);
        let both = conflict("          \"text\": \"a\"", "          \"text\": \"b\"", line_end);
        let marked = text.replace(&format!("          \"text\": \"a\"{line_end}"), &both);
        assert_ne!(marked, text);
        let mut files = ours;
        files.insert("layouts/V3.json".into(), marked.into_bytes());
        assert_eq!(refused(&files)?, format!("layouts/V3.json has the marks of a Git conflict from line 32 on. {to_do}"));
    }
    Ok(())
}

#[test]
fn conflict_marks_in_the_manifest_or_the_technology_lock_are_named() -> Result<()> {
    let dir = folder_with(&texts(&base()?)?)?;
    let lock = dir.path().join(TECHNOLOGY_LOCK);
    let marks = conflict("version = \"2\"", "version = \"3\"", "\n");
    write(&lock, &format!("name = \"sky130\"\n{marks}sha256 = \"{}\"\n", "ab".repeat(32)))?;
    let to_do = "has the marks of a Git conflict from line 2 on. Keep the lines of one version and remove the marks.";
    let reason = |refusal| if let Refusal::Invalid { reason, .. } = refusal { reason } else { refusal.to_string() };
    assert_eq!(load_with_technology(dir.path()).map_err(reason).err(), Some(format!("{} {to_do}", lock.display())));
    assert_eq!(read_manifest(dir.path())?, manifest());

    let path = dir.path().join(PROJECT_FILE);
    let marks = conflict("schema_version = 1", "schema_version = 2", "\n");
    write(&path, &format!("name = \"amplifier\"\n{marks}created_with = \"test\"\n"))?;
    let expected = Some(format!("{} {to_do}", path.display()));
    assert_eq!(load(dir.path()).map_err(reason).err(), expected);
    assert_eq!(read_manifest(dir.path()).map_err(reason).err(), expected);
    Ok(())
}

/// Without the attributes Git joins two versions of one rectangle, and nothing is wrong with the files. Only a comparison
/// of the versions finds it.
#[test]
fn a_mixture_of_two_changes_opens() -> Result<()> {
    let moved = |x0: i64, x1: i64| -> Result<Database> {
        let mut db = base()?;
        let geometry = Geometry::Rect(Rect { min: Point { x: x0, y: 0 }, max: Point { x: x1, y: 5 } });
        db.set_shape_geometry(ViewId(3), ShapeId(4), geometry)?;
        Ok(db)
    };
    let mixed = folder_with(&texts(&moved(-20, 90)?)?)?;
    assert_eq!(load(mixed.path())?.1, moved(-20, 90)?);
    assert_eq!(moved(-20, 10)?.revision()?, moved(0, 90)?.revision()?, "design.json is the same on both branches");
    Ok(())
}

#[test]
fn damage_that_no_merge_leaves_is_reported_without_git() -> Result<()> {
    for (from, to, expected) in [("{", "", "layouts/V3.json: "), ("\"kind\"", "\"sort\"", "layouts/V3.json: unknown field `sort`")] {
        let mut files = texts(&base()?)?;
        let text = String::from_utf8(files["layouts/V3.json"].clone()).unwrap().replacen(from, to, 1);
        files.insert("layouts/V3.json".into(), text.into_bytes());
        let reason = refused(&files)?;
        assert!(reason.starts_with(expected) && !reason.contains("Git"), "{reason}");
    }
    // A text may look like a mark. It is on one line with its member, so no line starts with it.
    let marked = with_label(ViewId(3), "<<<<<<< x\n<<<<<<< y")?;
    assert_eq!(load(folder_with(&texts(&marked)?)?.path())?.1, marked);
    Ok(())
}

/// Design files that are each readable and do not belong together.
#[test]
fn files_that_do_not_fit_together_name_a_merge_as_a_cause() -> Result<()> {
    let files = texts(&base()?)?;
    let edited = |path: &str, from: &str, to: &str| {
        let mut files = files.clone();
        let text = String::from_utf8(files[path].clone()).unwrap();
        assert!(text.contains(from), "{path} has no {from}");
        files.insert(path.into(), text.replacen(from, to, 1).into_bytes());
        files
    };
    let mut without = files.clone();
    without.remove("layouts/V3.json");
    for (files, expected) in [
        (without, "the saved design is inconsistent: cell \"ONE\" lists view ViewId(3), which is not its own."),
        (edited("layouts/V3.json", "\"id\": 3", "\"id\": 5"), "layouts/V3.json holds Layout view ViewId(5)."),
        (edited("libraries/L1.json", "\"id\": 1,", "\"id\": 9,"), "libraries/L1.json holds library LibraryId(9)."),
        (edited("libraries/L1.json", "\"library\": 1,", "\"library\": 9,"), "libraries/L1.json holds cell \"ONE\" of another library."),
    ] {
        assert_eq!(refused(&files)?, format!("{expected}{HINT}"));
    }
    let mut twice = files.clone();
    let text = String::from_utf8(texts(&with_label(ViewId(3), "a")?)?.remove("layouts/V3.json").unwrap()).unwrap();
    twice.insert("layouts/V3.json".into(), text.replacen("\"id\": 8", "\"id\": 4", 1).into_bytes());
    assert_eq!(refused(&twice)?, format!("layouts/V3.json lists ShapeId(4) twice.{HINT}"));
    Ok(())
}

/// What a merge needs to know of a design that does not open: which files have come from where.
#[test]
fn the_files_of_a_design_that_does_not_open_can_be_read_one_by_one() -> Result<()> {
    let (ours, theirs) = (with_label(ViewId(3), "a")?, with_label(ViewId(6), "b")?);
    let mut files = texts(&ours)?;
    files.insert("layouts/V6.json".into(), texts(&theirs)?.remove("layouts/V6.json").unwrap());
    refused(&files)?;
    let mut parts = ours.to_parts();
    parts.views[1] = theirs.view(ViewId(6))?.clone();
    let read = |files: &BTreeMap<String, Vec<u8>>| read_parts(folder_with(files)?.path());
    assert_eq!(read(&files)?, parts);

    // Files that cannot be read are left out, also the one with the counter.
    files.insert("design.json".into(), conflict("  \"next_id\": 9", "  \"next_id\": 10", "\n").into_bytes());
    files.insert("layouts/V3.json".into(), b"{".to_vec());
    files.insert("libraries/L1.json".into(), files["layouts/V6.json"].clone());
    let nothing = DatabaseParts { next_id: 0, revision: Revision(0), libraries: vec![], cells: vec![], views: vec![] };
    assert_eq!(read(&files)?, DatabaseParts { views: parts.views[1..].to_vec(), ..nothing.clone() });

    // Its counter and its revision are the higher ones, if both versions of them can be read.
    let counters = |next_id: u64, revision: u64| format!("  \"next_id\": {next_id},\n  \"revision\": {revision}");
    let marked = |marks: String| format!("{{\n  \"format\": \"siliconcraft-design/1\",\n{marks}}}\n");
    let (ours, theirs) = (counters(9, 21), counters(10, 20));
    let with_base = format!("<<<<<<< HEAD\n{ours}\n||||||| 1a2b3c4\n{}\n=======\n{theirs}\n>>>>>>> feature\n", counters(8, 7));
    let both = (10, Revision(21));
    for (marks, expected) in [
        (conflict(&ours, &theirs, "\n"), both),
        (conflict(&ours, &theirs, "\r\n"), both),
        (conflict(&theirs, &ours, "\n"), both),
        (with_base, both),
        (conflict(&ours, "", "\n"), (0, Revision(0))),
    ] {
        files.insert("design.json".into(), marked(marks).into_bytes());
        let parts = read(&files)?;
        assert_eq!((parts.next_id, parts.revision), expected);
    }

    // Without this file they are 0 too, and the others still show what is there.
    files.remove("design.json");
    let dir = folder_with(&files)?;
    let design = dir.path().join("design.json");
    fs::remove_file(&design).map_err(|e| folder::io_error("test", &design, e))?;
    assert_eq!(read_parts(dir.path())?, DatabaseParts { views: parts.views[1..].to_vec(), ..nothing });
    Ok(())
}

#[test]
fn a_new_project_tells_git_to_keep_its_design_files_whole() -> Result<()> {
    let dir = folder_with(&texts(&design()?)?)?;
    let path = dir.path().join(".gitattributes");
    let text = fs::read_to_string(&path).map_err(|e| folder::io_error("test", &path, e))?;
    let (comments, lines): (Vec<_>, Vec<_>) = text.lines().partition(|line| line.starts_with('#'));
    assert!(comments.join(" ").contains("siliconcraft-cli merge --help"), "{text}");
    let patterns = ["/design.json", "/libraries/*.json", "/layouts/*.json", "/schematics/*.json", "/views/*.json"];
    assert_eq!(lines, patterns.map(|pattern| format!("{pattern} text eol=lf -merge")));

    // They match every design file and none of the others.
    let matches = |path: &str| {
        let name = format!("/{path}");
        patterns.iter().any(|pattern| match pattern.split_once('*') {
            Some((start, end)) => name.strip_prefix(start).and_then(|rest| rest.strip_suffix(end)).is_some_and(|name| !name.contains('/')),
            None => name == *pattern,
        })
    };
    let kinds = [ViewKind::Schematic, ViewKind::Symbol, ViewKind::Layout, ViewKind::Abstract, ViewKind::Behavioural, ViewKind::ExtractedNetlist];
    let views = kinds.map(|kind| document_path(DocumentId::View(kind, ViewId(u64::MAX))));
    for path in views.into_iter().chain([document_path(DocumentId::Library(siliconcraft_database::LibraryId(1))), "design.json".into()]) {
        assert!(matches(&path) && folder::is_document_path(&path), "{path}");
    }
    assert!(!matches(PROJECT_FILE) && !matches(TECHNOLOGY_LOCK) && !matches("notes/design.json"));
    Ok(())
}

/// The file is the person's to change. No save touches it, and a project without it is as good as before.
#[test]
fn saving_leaves_the_attributes_alone() -> Result<()> {
    let dir = folder_with(&BTreeMap::new())?;
    let path = dir.path().join(".gitattributes");
    write(&path, "*.gds binary\n")?;
    save(dir.path(), &base()?)?;
    assert_eq!(fs::read(&path).ok().as_deref(), Some(&b"*.gds binary\n"[..]));

    fs::remove_file(&path).map_err(|e| folder::io_error("test", &path, e))?;
    let (project, db, _) = load_with_technology(dir.path())?;
    save_checked(dir.path(), &project, &mut knows(&db), &design()?)?;
    assert_eq!(load(dir.path())?.1, design()?);
    assert!(!path.exists());
    Ok(())
}
