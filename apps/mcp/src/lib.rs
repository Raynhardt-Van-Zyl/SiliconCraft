//! The MCP server: the engine's commands as tools for AI agents, over stdio
//!
//! - Design: DESIGN_SPEC.md §14
//! - Milestone: M2
//! - Reuse: Build on SolidCraft's app-independent `solidcraft-mcp-server` and `solidcraft-control` (tangency-labs/solidcraft crates/mcp-server, crates/control) as git dependencies, as PCBCraft's `pcbcraft-mcp` does.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_engine::Session;
pub use siliconcraft_refusal::{Refusal, Result};

/// The tools the server offers (DESIGN_SPEC.md §14.1).
pub const TOOLS: [&str; 13] = [
    "project.inspect",
    "library.list_cells",
    "schematic.create_device",
    "schematic.connect_terminals",
    "layout.create_polygon",
    "layout.place_pcell",
    "layout.route_net",
    "layout.measure_distance",
    "simulation.run",
    "verification.run_drc",
    "verification.run_lvs",
    "verification.get_coverage",
    "export.write_gds",
];

/// A tool's description and input schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub input_schema: String,
}

/// TODO(M2): Specs for every tool in `TOOLS`.
pub fn tool_specs() -> Result<Vec<ToolSpec>> {
    Err(Refusal::not_implemented("mcp::tool_specs", "§14"))
}

/// TODO(M2): Call a tool with JSON arguments; edits go through the session's command path.
pub fn call_tool(session: &mut Session, name: &str, arguments: &str) -> Result<String> {
    Err(Refusal::not_implemented("mcp::call_tool", "§14"))
}

/// TODO(M2): Serve MCP over stdio until the client disconnects.
pub fn serve_stdio(session: &mut Session) -> Result<()> {
    Err(Refusal::not_implemented("mcp::serve_stdio", "§14"))
}

/// TODO(M2): Open a project and serve it.
pub fn run(args: &[String]) -> Result<()> {
    Err(Refusal::not_implemented("mcp::run", "§14"))
}
