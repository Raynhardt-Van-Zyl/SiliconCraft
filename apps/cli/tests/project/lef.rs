//! Cell abstracts from and to LEF.

use super::*;

const CELLS: &str = "VERSION 5.8 ;
LAYER met1
  TYPE ROUTING ;
END met1
MACRO AMP
  CLASS CORE ;
  FOREIGN AMP ;
  SIZE 4 BY 2 ;
  PIN IN
    DIRECTION INPUT ;
    ANTENNAGATEAREA 0.1 ;
    PORT
      LAYER met1 ;
      RECT 0 0 0.002 0.001 ;
    END
  END IN
  PIN OUT
    PORT
      LAYER met1 ;
      RECT 3 1 3.5 1.5 ;
    END
  END OUT
  OBS
    LAYER OVERLAP ;
    RECT 0 0 4 2 ;
    LAYER met2=top ;
    RECT 1 1 2 2 ;
  END
END AMP
MACRO FILL
  SIZE 0.5 BY 2 ;
END FILL
END LIBRARY
";

const LAYERS: [&str; 6] = ["--layer-map", "91=met1", "--layer-map", "92=met2=top", "--skip-layer", "OVERLAP"];

/// A project whose library `incoming` has a layout of `AMP`, and the abstracts as `cells.lef`.
fn with_layout(sandbox: &Sandbox) -> PathBuf {
    let destination = import_destination(sandbox);
    let (_, mut database) = siliconcraft_storage::load(&destination).unwrap();
    let library = database.libraries().next().unwrap().id;
    let cell = database.create_cell(library, "AMP").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    let shape = Rect { min: Point { x: 0, y: 0 }, max: Point { x: 100, y: 100 } };
    database.insert_shape(view, LayerId(91), Geometry::Rect(shape)).unwrap();
    siliconcraft_storage::save(&destination, &database).unwrap();
    fs::write(sandbox.0.join("cells.lef"), CELLS).unwrap();
    destination
}

fn import(sandbox: &Sandbox, library: &str, file: &str) -> Command {
    let mut command = sandbox.cli();
    command.args(["import-lef", "received", file, "--library", library]).args(LAYERS);
    command
}

#[test]
fn abstracts_go_through_a_project_to_an_equal_file() {
    let sandbox = Sandbox::new();
    let destination = with_layout(&sandbox);
    let output = summary(&import(&sandbox, "incoming", "cells.lef").arg("--json").output().unwrap());
    let (_, saved) = siliconcraft_storage::load(&destination).unwrap();
    let library = saved.libraries().next().unwrap().id;
    let [amplifier, fill] = ["AMP", "FILL"].map(|name| saved.find_cell(library, name).unwrap());
    let on_pin = |line: u32, pin: &str| format!("at line {line} in macro \"AMP\", pin \"{pin}\"");
    assert_eq!(
        output,
        json!({
            "library": "incoming",
            "file": "cells.lef",
            "revision": saved.revision().unwrap().0,
            "new_cells": [{"id": fill.0, "name": "FILL"}],
            "extended_cells": [{"id": amplifier.0, "name": "AMP"}],
            "not_kept": [
                {"record": "LAYER definition", "count": 1, "first": "at line 2"},
                {"record": "ANTENNAGATEAREA on PIN", "count": 1, "first": on_pin(11, "IN")},
                {"record": "geometry on layer \"OVERLAP\" in OBS", "count": 1, "first": "at line 25 in macro \"AMP\""},
            ],
            "warnings": [
                format!("pins without a DIRECTION, which are read as INPUT: 1, first {}", on_pin(17, "OUT")),
                "pins with no layout shape under them on the same layer: 1, first pin \"OUT\" of cell \"AMP\"",
            ],
        })
    );
    let view = saved.view(saved.find_view(amplifier, ViewKind::Abstract).unwrap().unwrap()).unwrap();
    let ports: Vec<_> = view.ports.values().map(|port| port.name.as_str()).collect();
    assert_eq!((ports, view.shapes.len()), (vec!["IN", "OUT"], 3));

    // The same abstracts in another library give the same file.
    let names = ["--layer-map", "91=met1", "--layer-map", "92=met2=top"];
    let export = |library: &str, file: &str| {
        let output = sandbox.cli().args(["export-lef", "received", file, "--library", library, "--json"]).args(names).output().unwrap();
        (summary(&output), fs::read_to_string(sandbox.0.join(file)).unwrap())
    };
    let (report, text) = export("incoming", "first.lef");
    assert_eq!(report["cells"], json!([{"id": amplifier.0, "name": "AMP"}, {"id": fill.0, "name": "FILL"}]));
    assert_eq!((&report["bytes"], &report["without_abstract"]), (&json!(text.len()), &json!([])));
    assert!(
        text.contains("  FOREIGN AMP 0 0 ;\n  ORIGIN 0 0 ;\n  SIZE 4 BY 2 ;\n") && text.contains("    LAYER met2=top ;\n    RECT 1 1 2 2 ;\n"),
        "{text}"
    );
    stdout(&sandbox.cli().args(["add-library", "received", "copy"]).output().unwrap());
    let again = summary(&import(&sandbox, "copy", "first.lef").arg("--json").output().unwrap());
    assert_eq!((again.get("warnings"), again.get("not_kept"), &again["extended_cells"]), (None, None, &json!([])));
    assert_eq!(export("copy", "second.lef").1, text);

    // An existing file is not replaced.
    let taken = sandbox.cli().args(["export-lef", "received", "first.lef", "--library", "copy", "--cell", "FILL"]).args(names).output().unwrap();
    assert!(stderr(&taken).contains("first.lef"));
    assert_eq!(fs::read_to_string(sandbox.0.join("first.lef")).unwrap(), text);
}

#[test]
fn the_text_reports_name_the_cells_and_what_was_not_kept() {
    let sandbox = Sandbox::new();
    let destination = with_layout(&sandbox);
    // Many more cells than one line names.
    let many: String = (0..30).map(|index| format!("MACRO C{index} SIZE 1 BY 1 ; END C{index}\n")).collect();
    fs::write(sandbox.0.join("cells.lef"), CELLS.replace("END LIBRARY", &format!("{many}END LIBRARY"))).unwrap();
    let output = import(&sandbox, "incoming", "cells.lef").output().unwrap();
    let (_, saved) = siliconcraft_storage::load(&destination).unwrap();
    let lines: Vec<_> = stdout(&output).lines().collect();
    let first = format!("Imported 32 abstract(s) into library \"incoming\" at revision {} from cells.lef", saved.revision().unwrap().0);
    assert_eq!(lines[0], first);
    assert!(lines[1].starts_with("New cells 31: \"FILL\", \"C0\", \"C1\", ") && lines[1].ends_with("\"C18\", ..."), "{}", lines[1]);
    assert_eq!(
        lines[2..5],
        [
            "Cells that the library had 1: \"AMP\"",
            "The file has statements that the design could not keep:",
            "  LAYER definition: 1, first at line 2"
        ]
    );
    assert!(lines.last().unwrap().starts_with("Warning: pins with no layout shape under them on the same layer: 1"));

    let (_, mut database) = siliconcraft_storage::load(&destination).unwrap();
    let library = database.libraries().next().unwrap().id;
    database.create_cell(library, "EMPTY").unwrap();
    siliconcraft_storage::save(&destination, &database).unwrap();
    let export = |cells: &[&str], file: &str| {
        let mut command = sandbox.cli();
        command.args(["export-lef", "received", file, "--library=incoming", "--layer-map", "91=met1", "--layer-map", "92=met2=top"]);
        stdout(&command.args(cells).output().unwrap()).to_owned()
    };
    let all = export(&[], "all.lef");
    assert!(all.starts_with("Exported 32 abstract(s) from library \"incoming\" at revision ") && all.contains(" to all.lef\n"), "{all}");
    assert!(all.ends_with("Cells without an abstract, which are not in the file 1: \"EMPTY\"\n"), "{all}");
    let one = export(&["--cell", "FILL"], "one.lef");
    assert!(one.starts_with("Exported 1 abstract(s)") && one.lines().count() == 1, "{one}");
    assert!(fs::read_to_string(sandbox.0.join("one.lef")).unwrap().contains("MACRO FILL\n  ORIGIN 0 0 ;\n  SIZE 0.5 BY 2 ;\nEND FILL\n"));
}

#[test]
fn refused_lef_commands_change_nothing() {
    let sandbox = Sandbox::new();
    let destination = with_layout(&sandbox);
    let original = siliconcraft_storage::load(&destination).unwrap();
    fs::write(sandbox.0.join("cut.lef"), CELLS.replace("END LIBRARY\n", "")).unwrap();
    let imports: &[(&[&str], &str)] = &[
        (&["cells.lef"], "--library is required"),
        (&["--library", "incoming"], "import-lef takes a project folder and a file"),
        (&["cells.lef", "more.lef", "--library", "incoming"], "import-lef takes a project folder and a file"),
        (&["cells.lef", "--library", "missing"], "no library named"),
        (&["missing.lef", "--library", "incoming"], "missing.lef"),
        (&["cells.lef", "--library", "incoming", "--layer-map", "met1"], "must use <native-id>=<lef-layer>"),
        (&["cells.lef", "--library", "incoming", "--layer-map", "x=met1"], "must use <native-id>=<lef-layer>"),
        (&["cells.lef", "--library", "incoming", "--layer-map", "91="], "must use <native-id>=<lef-layer>"),
        (&["cells.lef", "--library", "incoming", "--layer-map", "91=a", "--layer-map", "91=b"], "native layer 91 is mapped more than once"),
        (
            &["cells.lef", "--library", "incoming", "--layer-map", "91=a", "--layer-map", "92=a"],
            "LEF layer \"a\" is mapped or skipped more than once",
        ),
        (&["cells.lef", "--library", "incoming", "--layer-map", "91=a", "--skip-layer", "a"], "LEF layer \"a\" is mapped or skipped more than once"),
        (&["cells.lef", "--library", "incoming", "--cell", "AMP"], "unexpected option \"--cell\""),
        (&["cells.lef", "--library", "incoming"], "\"met1\" (line 13), \"OVERLAP\" (line 24), \"met2=top\" (line 26)"),
        (&["cut.lef", "--library", "incoming"], "it may be cut off"),
    ];
    for (args, reason) in imports {
        let output = sandbox.cli().args(["import-lef", "received"]).args(*args).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert_eq!(siliconcraft_storage::load(&destination).unwrap(), original);
    }
    let exports: &[(&[&str], &str)] = &[
        (&["out.lef", "--library", "incoming"], "no cell of library \"incoming\" has an abstract"),
        (&["out.lef", "--library", "incoming", "--cell", "AMP"], "cell \"AMP\": it has no abstract view"),
        (&["out.lef", "--library", "incoming", "--skip-layer", "a"], "unexpected option \"--skip-layer\""),
        (&["out.lef"], "--library is required"),
    ];
    for (args, reason) in exports {
        let output = sandbox.cli().args(["export-lef", "received"]).args(*args).output().unwrap();
        assert!(stderr(&output).contains(reason), "{}", stderr(&output));
        assert!(!sandbox.0.join("out.lef").exists());
    }
    let help = sandbox.cli().args(["import-lef", "--help"]).output().unwrap();
    assert!(stdout(&help).contains("export-lef <dir> <file> --library <name> [--cell <name>]..."));
}
