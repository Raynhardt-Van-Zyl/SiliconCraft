//! `merge` in the folders that its help makes with Git. The files are those that Git 2.55 leaves (ADR 0008), so these
//! tests need no Git.

use siliconcraft_engine::ViewId;

use super::readme::is_the_same_in_every_shell;
use super::*;

/// Commands of the help that shells read in different ways, and where each was tried.
const TRIED: [(&str, &str); 4] = [
    ("git worktree add --detach ../merge-base $(git merge-base --all HEAD MERGE_HEAD)", "Git Bash, PowerShell 7 and Windows PowerShell 5.1"),
    ("git worktree add --detach ../merge-base $(git merge-base --all HEAD^1 HEAD^2)", "Git Bash, PowerShell 7 and Windows PowerShell 5.1"),
    ("git worktree add --detach ../merge-ours HEAD^1", "Git Bash, PowerShell 7 and Windows PowerShell 5.1"),
    ("git worktree add --detach ../merge-theirs HEAD^2", "Git Bash, PowerShell 7 and Windows PowerShell 5.1"),
];

fn rect(x0: i64, x1: i64) -> Geometry {
    Geometry::Rect(Rect { min: Point { x: x0, y: 0 }, max: Point { x: x1, y: 5 } })
}

fn save(project: &Path, design: &Database) {
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    let manifest = siliconcraft_storage::ProjectManifest { name: "amplifier".into(), schema_version: 1, created_with: "test".into() };
    siliconcraft_storage::create(project, &manifest).unwrap();
    siliconcraft_storage::save(project, design).unwrap();
}

/// A repository with a project, and beside it the copies that the help makes. ONE has layout 3 and TWO has layout 6.
struct Merge {
    sandbox: Sandbox,
}

impl Merge {
    fn new(ours: impl Fn(&mut Database), theirs: impl Fn(&mut Database)) -> Self {
        let sandbox = Sandbox::new();
        let mut base = Database::new().unwrap();
        let library = base.create_library("analog").unwrap();
        for cell in ["ONE", "TWO"] {
            let cell = base.create_cell(library, cell).unwrap();
            let view = base.add_view(cell, ViewKind::Layout).unwrap();
            base.insert_shape(view, LayerId(1), rect(0, 10)).unwrap();
        }
        let (mut of_ours, mut of_theirs) = (base.clone(), base.clone());
        ours(&mut of_ours);
        theirs(&mut of_theirs);
        for (folder, design) in [("repo", &of_ours), ("merge-base", &base), ("merge-ours", &of_ours), ("merge-theirs", &of_theirs)] {
            save(&sandbox.0.join(folder).join("amplifier"), design);
        }
        Self { sandbox }
    }

    /// Both branches label another cell, and Git takes both files and sees no conflict.
    fn labels() -> Self {
        let label = |text: &str| Geometry::Label { at: Point { x: 1, y: 1 }, text: text.into() };
        let label = |view: u64, text: &'static str| move |db: &mut Database| assert!(db.insert_shape(ViewId(view), LayerId(1), label(text)).is_ok());
        let here = Self::new(label(3, "a"), label(6, "b"));
        let file = "amplifier/layouts/V6.json";
        fs::copy(here.sandbox.0.join("merge-theirs").join(file), here.sandbox.0.join("repo").join(file)).unwrap();
        here
    }

    fn project(&self) -> PathBuf {
        self.sandbox.0.join("repo/amplifier")
    }

    /// Run a command as a person does at the top of the repository.
    fn run(&self, line: &str) -> Output {
        self.sandbox.cli().current_dir(self.sandbox.0.join("repo")).args(line.split(' ')).output().unwrap()
    }
}

/// The command as the help has it, without the name of the program.
fn command_of_the_help(sandbox: &Sandbox) -> String {
    let help = sandbox.cli().args(["merge", "--help"]).output().unwrap();
    let command = stdout(&help).lines().find_map(|line| line.trim().strip_prefix("siliconcraft-cli merge ./amplifier "));
    format!("merge ./amplifier {}", command.unwrap())
}

#[test]
fn a_project_that_git_merged_cleanly_opens_after_the_command_of_the_help() {
    let merge = Merge::labels();
    let refused = merge.run("info ./amplifier");
    let expected = "the saved design is inconsistent: identifier 8 is used twice, by a shape in layout view 3 of cell \"ONE\" in library \"analog\" and \
                    by a shape in layout view 6 of cell \"TWO\" in library \"analog\". If Git merged two branches of this project, that can be the \
                    cause, also when it reported no conflict. Each branch still has its own design, and siliconcraft-cli merge --help says how to \
                    combine them.";
    assert!(stderr(&refused).contains(expected), "{}", stderr(&refused));

    let command = command_of_the_help(&merge.sandbox);
    let joined = fs::read(merge.project().join("layouts/V6.json")).unwrap();
    let report = merge.run(&command);
    let expected = "Merged both designs into ./amplifier at revision 9\nThe project as it was is in ./amplifier/before-merge-1, which Git \
                    ignores. To go back, remove design.json and the numbered .json files, such as layouts/V3.json, in libraries, layouts, \
                    schematics and views of ./amplifier, and copy those of that folder to their places. Remove the folder when you no longer need it\nOurs, since the base\n  changed the layout of cell \"ONE\" in library \
                    \"analog\"\nTheirs, since the base\n  changed the layout of cell \"TWO\" in library \"analog\"\nNew identifiers of objects of \
                    theirs. A script, a testbench or a net name such as _n12_Y from theirs needs the new number\n  8 is now 9\nEvery cell is as in \
                    ours or as in theirs, with all that it places. No electrical or design rule was checked.\n";
    assert_eq!((report.status.code(), stdout(&report)), (Some(0), expected));
    assert!(stdout(&merge.run("info ./amplifier")).contains("Revision 9"));
    assert_eq!(fs::read(merge.project().join("before-merge-1/layouts/V6.json")).unwrap(), joined);

    // Another run, as with the folders of an earlier merge, does not say that anything was merged.
    let again = merge.run(&command);
    let lines: Vec<_> = stdout(&again).lines().collect();
    assert!(lines[0].starts_with("Nothing was written, because ./amplifier already had this merged design at revision 9. "));
    assert_eq!(lines[1], "The last copy that a merge has kept is ./amplifier/before-merge-1");
    let json = summary(&merge.run(&format!("{command} --json")));
    assert_eq!((&json["status"], &json["project"], &json["revision"]), (&json!("merged_before"), &json!("./amplifier"), &json!(9)));
    assert_eq!(json["renumbered"], json!([{ "theirs": 8, "count": 1, "merged": 9 }]));
    let merge = Merge::labels();
    let json = summary(&merge.run(&format!("{command} --json")));
    assert_eq!((&json["status"], &json["kept"]), (&json!("merged"), &json!("./amplifier/before-merge-1")));
    assert_eq!(json["replaced"], Value::Null);
}

/// The person goes back as the report says, and has every file of the design as it was. A file of their own beside them is in
/// no copy, so the report may not ask to remove it.
#[test]
fn an_edit_after_the_git_merge_is_replaced_only_if_asked_and_can_be_brought_back() {
    let merge = Merge::labels();
    let project = merge.project();
    let mut edited = siliconcraft_storage::load(&merge.sandbox.0.join("merge-ours/amplifier")).unwrap().1;
    edited.create_library("late").unwrap();
    edited.insert_shape(ViewId(6), LayerId(1), rect(0, 20)).unwrap();
    save(&merge.sandbox.0.join("edited"), &edited);
    for file in ["design.json", "libraries/L9.json", "layouts/V6.json"] {
        fs::copy(merge.sandbox.0.join("edited").join(file), project.join(file)).unwrap();
    }
    fs::write(project.join("layouts/notes.json"), "{}").unwrap();
    let command = command_of_the_help(&merge.sandbox);
    let refused = merge.run(&command);
    let expected = "the project in ./amplifier has library \"late\" as in none of the three versions. It was edited after the Git merge";
    assert!(stderr(&refused).contains(expected) && stderr(&refused).contains("add --replace"), "{}", stderr(&refused));
    assert_eq!((refused.status.code(), project.join("before-merge-1").exists()), (Some(1), false));

    let report = merge.run(&format!("{command} --replace"));
    let line = "\nNot in the result, because of --replace: the project in ./amplifier has library \"late\" as in none of the three versions. ";
    assert!(stdout(&report).contains(line), "{}", stdout(&report));
    // Whoever reads only the report has to find all that is not in the result.
    let line = "Git joined two changes of it. The same holds for the layout of cell \"TWO\" in library \"analog\". If the ";
    assert!(stdout(&report).contains(line) && stderr(&refused).contains(line), "{}", stdout(&report));
    assert_eq!(siliconcraft_storage::load(&project).unwrap().1.libraries().count(), 1);
    let line = "To go back, remove design.json and the numbered .json files, such as layouts/V3.json, in ";
    assert!(stdout(&report).contains(line), "{}", stdout(&report));

    let folders = ["libraries", "layouts", "schematics", "views"];
    let designs = |project: &Path| {
        let files = folders.iter().filter_map(|folder| fs::read_dir(project.join(folder)).ok()).flatten().map(|entry| entry.unwrap().path());
        let is_numbered = |name: &str| name.ends_with(".json") && name.bytes().any(|byte| byte.is_ascii_digit());
        files.filter(|path| is_numbered(path.file_name().unwrap().to_str().unwrap())).chain([project.join("design.json")]).collect::<Vec<_>>()
    };
    designs(&project).iter().for_each(|file| fs::remove_file(file).unwrap());
    let kept = project.join("before-merge-1");
    for file in designs(&kept) {
        fs::copy(&file, project.join(file.strip_prefix(&kept).unwrap())).unwrap();
    }
    assert_eq!(siliconcraft_storage::load(&project).unwrap().1, edited);
    assert_eq!(fs::read_to_string(project.join("layouts/notes.json")).unwrap(), "{}");
}

#[test]
fn the_lines_of_a_conflict_can_be_pasted_to_solve_it() {
    let one = ViewId(3);
    for (side, x) in [("ours", -20), ("theirs", 0)] {
        let merge = Merge::new(
            |db| drop(db.set_shape_geometry(one, ShapeId(4), rect(-20, 10)).unwrap()),
            |db| drop(db.set_shape_geometry(one, ShapeId(4), rect(0, 90)).unwrap()),
        );
        let command = command_of_the_help(&merge.sandbox);
        let before = fs::read(merge.project().join("layouts/V3.json")).unwrap();
        let stopped = merge.run(&command);
        assert_eq!((stopped.status.code(), stopped.stderr.is_empty()), (Some(2), true));
        assert_eq!(fs::read(merge.project().join("layouts/V3.json")).unwrap(), before);
        let text = String::from_utf8(stopped.stdout).unwrap();
        let listed = |version: &str| text.lines().find_map(|line| line.trim().strip_prefix(&format!("{version}: "))).unwrap();
        for version in ["base", "ours", "theirs"] {
            assert_eq!(listed(version), format!("../merge-{version}/amplifier/layouts/V3.json"));
            assert!(merge.sandbox.0.join("repo").join(listed(version)).is_file());
        }
        let json = merge.run(&format!("{command} --json"));
        assert_eq!(json.status.code(), Some(2));
        let json: Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!((&json["status"], &json["conflicts"][0]["take"]), (&json!("conflicts"), &json!("layouts/V3.json")));

        let line = text.lines().map(str::trim).find(|line| line.starts_with(&format!("--take-{side} "))).unwrap();
        let report = merge.run(&format!("{command} {line}"));
        let other = if side == "ours" { "theirs" } else { "ours" };
        assert!(stdout(&report).contains(&format!("\n  {other}: the layout of cell \"ONE\" in library \"analog\"\n")), "{}", stdout(&report));
        let design = siliconcraft_storage::load(&merge.project()).unwrap().1;
        let drawn: Vec<_> = design.view(one).unwrap().shapes.values().map(|shape| shape.geometry.clone()).collect();
        assert_eq!(drawn, [if side == "ours" { rect(x, 10) } else { rect(x, 90) }]);
    }
}

#[test]
fn a_merge_that_cannot_run_says_why() {
    let merge = Merge::labels();
    let exchanged = "merge ./amplifier --base ../merge-ours/amplifier --ours ../merge-base/amplifier --theirs ../merge-theirs/amplifier";
    let refused = merge.run(exchanged);
    assert_eq!(refused.status.code(), Some(1));
    let expected = "ours in ../merge-base/amplifier is at revision 7 with next_id 8, and the base in ../merge-ours/amplifier at revision 8";
    assert!(stderr(&refused).contains(expected), "{}", stderr(&refused));
    let refused = merge.run("merge ./amplifier");
    assert!(refused.status.code() == Some(1) && stderr(&refused).contains("merge --help says how Git makes it"));
}

/// Every command of the help is one that this test knows. The program's own is run above, and the ones of Git are pasted
/// into other shells too.
#[test]
fn the_help_has_commands_for_every_shell() {
    let sandbox = Sandbox::new();
    let help = sandbox.cli().args(["merge", "--help"]).output().unwrap();
    let is_command = |line: &&str| line.starts_with("  git ") || line.starts_with("  siliconcraft-cli merge ./");
    let commands: Vec<_> = stdout(&help).lines().filter(is_command).map(str::trim).collect();
    assert_eq!(commands.len(), 12);
    for command in &commands {
        assert!(is_the_same_in_every_shell(command) || TRIED.iter().any(|(tried, _)| tried == command), "{command}");
    }
    assert!(TRIED.iter().all(|(tried, _)| commands.contains(tried)));
}
