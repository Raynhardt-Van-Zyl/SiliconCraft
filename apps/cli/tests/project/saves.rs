//! What a command says when its save fails, and what the next command finds.

use siliconcraft_engine::Refusal;
use siliconcraft_storage::faults::during_saves;

use super::*;

#[test]
fn a_command_whose_save_fails_says_whether_its_edit_is_saved() {
    let sandbox = Sandbox::new();
    stdout(&sandbox.cli().args(["new", "amplifier"]).output().unwrap());
    let project = sandbox.0.join("amplifier");
    let mut libraries = Vec::new();
    for (failing, saved) in [("checked", false), ("committed", true), ("durable", true), ("prepared", false)] {
        let args = ["add-library", project.to_str().unwrap(), failing].map(str::to_owned);
        let fail = move |step: &str| if step == failing { Err(Refusal::io("test", "disk removed")) } else { Ok(()) };
        let refusal = during_saves(fail, || siliconcraft_cli::run(&args)).unwrap_err().to_string();
        assert!(refusal.contains(if saved { "the design is saved all the same" } else { "nothing was saved" }), "{refusal}");
        if saved {
            libraries.push(failing);
        }
        // The next command opens the project, which finishes the save.
        let info = summary(&sandbox.cli().args(["info", "amplifier", "--json"]).output().unwrap());
        assert_eq!(info["libraries"], json!(libraries), "{failing}");
        assert_eq!(fs::read_dir(&project).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(".silicon")).count(), 0);
    }
}
