//! `siliconcraft-mcp`: the MCP server over stdio.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match siliconcraft_mcp::run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            siliconcraft_mcp::tell(&format!("{refusal}\n"));
            ExitCode::FAILURE
        }
    }
}
