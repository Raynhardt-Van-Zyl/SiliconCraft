//! The part of the Model Context Protocol that serving tools over standard input and output needs:
//! JSON-RPC 2.0 with one message per line, the lifecycle, tool definitions and argument checks.
//!
//! Ported from SolidCraft's `solidcraft-mcp-server`; each file names its source and what changed.
//! `protocol/NOTICE` and ATTRIBUTION.md carry its notices. Nothing here knows about chip design.

mod schema;
mod server;
#[cfg(test)]
mod tests;

pub(crate) use schema::{Effect, GDS_FILE_PATTERN, MAX_EXACT, NAME_PATTERN, NETLIST_FILE_PATTERN, exact_integer, object, tool};
pub(crate) use server::{Info, Server, Tools, text_result};

#[cfg(test)]
pub(crate) use schema::{PATTERNS, check};
