//! What the commands that need a PDK package say when a project has none, or when they get none or another one.

use super::schematic::{PDK, project, run, write_documented_package};
use super::*;

/// The commands that cannot do without a package, for a project with the name in the place of `{}`.
const NEED_A_PACKAGE: [&str; 10] = [
    "drc {} AMP --library digital",
    "nets {} AMP --library digital",
    "lvs {} AMP --library digital --netlist amp.cir --top AMP",
    "off-grid {} AMP --library digital",
    "snap {} AMP --library digital",
    "schematic device {} INV MN nmos_core --at 0,0 --library digital",
    "schematic set {} INV MN w=1u --library digital",
    "schematic erc {} INV --library digital",
    "schematic netlist {} INV inv.cir --library digital",
    "simulate {} INV --library digital --testbench tb.cir",
];

/// The commands that take one but can do without it.
const TAKE_A_PACKAGE: [&str; 11] = [
    "info {}",
    "schematic create {} INV --library digital",
    "schematic place {} INV X1 AMP --at 0,0 --library digital",
    "schematic move {} INV X1 --at 0,0 --library digital",
    "schematic wire {} INV 0,0 0,200 --library digital",
    "schematic label {} INV A 0,0 --library digital",
    "schematic junction {} INV 0,0 --library digital",
    "schematic port {} INV A input 0,0 --library digital",
    "schematic remove {} INV --instance X1 --library digital",
    "schematic symbol {} INV --library digital",
    "schematic list {} INV --library digital",
];

fn all_with(project: &str, package: &str) -> impl Iterator<Item = String> {
    let commands = NEED_A_PACKAGE.iter().chain(&TAKE_A_PACKAGE);
    commands.map(move |command| format!("{} --pdk {package}", command.replace("{}", project)))
}

#[test]
fn a_project_without_a_package_gets_one_message_from_every_command() {
    let sandbox = Sandbox::new();
    write_documented_package(&sandbox);
    let database = project_with_flat_layouts(&sandbox);
    let expected = "engine::Session::open_with_pdk does not support this: the project was made without a PDK package, and one cannot be added \
                    later. To work with a package, make a new project with it: siliconcraft-cli new <new folder> --pdk <package folder>\n";
    for command in all_with("amplifier", PDK) {
        assert_eq!(run(&sandbox, &command, 1), expected, "{command}");
    }
    // A package that is not there gives the same answer: to find it would not help.
    assert_eq!(run(&sandbox, "info amplifier --pdk missing", 1), expected);
    assert_eq!(siliconcraft_storage::load(&sandbox.0.join("amplifier")).unwrap().1, database);
    let info = run(&sandbox, "info amplifier", 0);
    assert!(info.contains("\nTechnology none: the project was made without a PDK package, and one cannot be added later\n"), "{info}");

    // The command in the message makes a project that the others take.
    let command = expected.trim_end().split("siliconcraft-cli ").nth(1).unwrap();
    run(&sandbox, &command.replace("<new folder>", "bound").replace("<package folder>", PDK), 0);
    run(&sandbox, "add-library bound digital", 0);
    run(&sandbox, &format!("schematic create bound INV --library digital --pdk {PDK}"), 0);
}

#[test]
fn a_command_without_the_package_of_its_project_asks_for_that_one() {
    let sandbox = project();
    run(&sandbox, "new bare", 0);
    for command in NEED_A_PACKAGE {
        // The command line is refused before the project is opened, so the answer has to be right for both kinds of project.
        for project in ["chip", "bare"] {
            let refused = run(&sandbox, &command.replace("{}", project), 1);
            assert!(refused.contains("--pdk is required "), "{command}: {refused}");
            let advice = ". Give the folder of the PDK package that the project was made with, which siliconcraft-cli info <dir> names. If the project \
                          was made without one, one cannot be added later: make a new project with siliconcraft-cli new <new folder> --pdk <package \
                          folder>\n";
            assert!(refused.ends_with(advice), "{command}: {refused}");
        }
    }
    assert!(run(&sandbox, "info chip", 0).contains("\nTechnology example 1.0.0 (SHA-256 "));
    // Whether this one needs the package depends on the project, so it can say which it is.
    let expected = "engine::Session::create_schematic does not support this: the name \"NEW\" cannot be checked against the devices of the PDK, \
                    because the technology of the project is not loaded: open the project with its installed PDK package, --pdk <folder> of \
                    \"example\" version \"1.0.0\"\n";
    assert_eq!(run(&sandbox, "schematic create chip NEW --library work", 1), expected);
}

#[test]
fn another_package_is_refused_with_both_names() {
    let sandbox = project();
    let digest = |project: &str| siliconcraft_storage::read_lock(&sandbox.0.join(project)).unwrap().sha256;
    let expected = |found: &str, sha256: &str| {
        format!(
            "engine::Session::open_with_pdk refused invalid input: the project was made with the PDK package \"example\" version \"1.0.0\" \
             (SHA-256 {}), and {found} (SHA-256 {sha256}). Open the project with the package that it was made with, unchanged. It cannot change \
             to another one\n",
            digest("chip")
        )
    };
    let manifest = sandbox.0.join(PDK).join("pdk.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("{text}\n")).unwrap();
    run(&sandbox, &format!("new changed --pdk {PDK}"), 0);
    let changed = expected(&format!("the package in {PDK} has the same name and version, but not the same files"), &digest("changed"));
    for command in all_with("chip", PDK) {
        assert_eq!(run(&sandbox, &command, 1), changed, "{command}");
    }

    fs::write(&manifest, text.replace("version = \"1.0.0\"", "version = \"1.1.0\"")).unwrap();
    run(&sandbox, &format!("new newer --pdk {PDK}"), 0);
    let newer = expected(&format!("{PDK} holds another one, \"example\" version \"1.1.0\""), &digest("newer"));
    assert_eq!(run(&sandbox, &format!("info chip --pdk {PDK}"), 1), newer);
}
