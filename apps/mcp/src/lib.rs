//! The MCP server: one project's design commands and queries as tools for AI agents, over stdio
//!
//! - Design: DESIGN_SPEC.md §14
//! - Milestone: M2
//! - Reuse: `protocol` is ported from SolidCraft's `solidcraft-mcp-server` (ATTRIBUTION.md). It is
//!   not a git dependency as first planned: SolidCraft's repository is 1.9 GB and needs Rust 1.98, and
//!   this workspace promises 1.95. SolidCraft's control channel is not used.
//!
//! **Status: implemented for layouts, schematics and their comparison.** The tools inspect the project,
//! edit layouts and schematics through the session's commands, check design and electrical rules, find the
//! nets of a layout, compare it with a schematic, and export GDSII and netlists. Each is defined once, with
//! the schema that its arguments are checked against. Simulation, GDSII import, routing and parametric cells have no
//! tools yet.
//!
//! - Without the editing permission no tool that changes the design is listed or runs.
//! - An edit names the revision it was written against and is refused when the design has moved on.
//! - Several edits of a schematic can be one undo step, all or none of them.
//! - Only a proven match of layout and schematic reads as one. An incomplete or undecided comparison says that
//!   it is no match.
//! - No tool reads a file that a client names. A netlist to compare with is text in the call.
//! - The person who starts the server chooses the PDK package. No tool adds one to a project that has none, and
//!   `--pdk` does not either: that is for good, and a person first has to check what the package calls the layers of
//!   the design. The server says which command does it.
//! - Edits stay in memory until `project.save`. Edits that are not saved are lost when the client
//!   disconnects, and the server says so on standard error.
//! - An answer has a size limit, and lists continue on the next page.

use std::ffi::OsString;
use std::io::{self, Write};

use siliconcraft_commands::Permission;
use siliconcraft_engine::Session;
pub use siliconcraft_refusal::{Refusal, Result};

use protocol::{Info, Server};
use tools::Project;

mod options;
mod protocol;
mod tools;

pub use options::{Options, Request, parse_args};

const HELP: &str = "\
Serve one SiliconCraft project to an AI agent over MCP, on standard input and output.

Usage
  siliconcraft-mcp <project dir> [--pdk <dir>] [--edit] [--export-dir <dir>]
  siliconcraft-mcp --help
  siliconcraft-mcp --version

--pdk loads the installed package that the project is bound to. Every check, the layer and device
lists, grid snapping, PDK devices in schematics and netlists need it. For a project without a package
first run siliconcraft-cli add-package <project dir> --pdk <dir>.
Without --edit the agent can read the design and not change it. With --edit its changes stay in
memory until it calls project.save. Changes that are not saved are lost when it disconnects.
--export-dir lets the agent write new GDSII and netlist files in that folder. It never replaces a
file.
";

const INFO: Info = Info {
    name: "siliconcraft-mcp",
    title: "SiliconCraft",
    version: env!("CARGO_PKG_VERSION"),
    // Room for a transaction of a few hundred commands or some shapes with thousands of points.
    max_line: 1024 * 1024,
};

/// Parse native arguments, excluding the executable name, and serve until the client disconnects.
pub fn run(args: &[OsString]) -> Result<()> {
    match parse_args(args)? {
        Request::Serve(options) => serve(options),
        Request::Help => {
            tell(HELP);
            Ok(())
        }
        Request::Version => {
            // No client is served, so this is the one use of standard output that is not the protocol.
            let line = format!("{} {}", INFO.name, INFO.version);
            writeln!(io::stdout().lock(), "{line}").map_err(|error| Refusal::io("mcp::version", format!("standard output: {error}")))
        }
    }
}

/// Write to the person who runs the server. While it serves, standard output is only for protocol messages. A
/// client may have closed standard error, which is no reason to fail.
pub fn tell(message: &str) {
    let _ = io::stderr().write_all(message.as_bytes());
}

fn serve(options: Options) -> Result<()> {
    let session = match &options.pdk {
        Some(pdk) => Session::open_with_pdk(&options.project, pdk)?,
        None => Session::open(&options.project)?,
    };
    let permission = if options.edit { Permission::Edit } else { Permission::ReadOnly };
    let mut server = Server::new(INFO, Project::new(session, permission, options.export_dir()?)?);
    let served = server.serve(io::stdin().lock(), io::stdout().lock());
    if server.tools().has_unsaved_changes()? {
        tell(
            "The client disconnected with changes that no save has confirmed. What is not saved is lost; the project folder is as the last save left it.\n",
        );
    }
    served.map_err(|error| Refusal::io("mcp::serve", format!("the connection to the client failed: {error}")))
}
