//! `siliconcraft`: the desktop app.

use std::process::ExitCode;

fn main() -> ExitCode {
    match siliconcraft_desktop::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            eprintln!("{refusal}");
            ExitCode::FAILURE
        }
    }
}
