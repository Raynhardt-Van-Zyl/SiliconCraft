//! The headless engine every interface drives: sessions, commands, queries, events and saves
//!
//! - Design: DESIGN_SPEC.md §5
//! - Milestone: M0
//! - Reuse: Follow PCBCraft's `pcbcraft-engine` Session (tangency-labs/pcbcraft crates/engine): one session type that the app, CLI and MCP server share.
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_commands::{ChangeSet, Transaction};
use siliconcraft_database::{CellId, Database, Revision};
use siliconcraft_pdk::{PdkLock, Technology};
pub use siliconcraft_refusal::{Refusal, Result};
use std::path::Path;
use std::sync::mpsc::Receiver;

/// Something that happened in a session, for the UI, the MCP server and result invalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Changed(ChangeSet),
    Saved { revision: Revision },
    ResultsStale { cells: Vec<CellId> },
}

/// A one-screen summary of an open project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub name: String,
    pub revision: Revision,
    pub technology: Option<PdkLock>,
    pub libraries: Vec<String>,
}

/// An open project: database, technology, history and subscribers.
#[derive(Debug, Default)]
pub struct Session {
    _todo: (),
}

impl Session {
    /// TODO(M0): Create a project in an empty folder, optionally bound to an installed PDK.
    pub fn create(dir: &Path, name: &str, pdk: Option<&Path>) -> Result<Session> {
        Err(Refusal::not_implemented("engine::Session::create", "§5"))
    }

    /// TODO(M0): Open a project folder.
    pub fn open(dir: &Path) -> Result<Session> {
        Err(Refusal::not_implemented("engine::Session::open", "§5"))
    }

    /// TODO(M0): Commit a transaction through the shared command path.
    pub fn execute(&mut self, transaction: Transaction) -> Result<ChangeSet> {
        Err(Refusal::not_implemented("engine::Session::execute", "§5"))
    }

    /// TODO(M0): Undo the last transaction.
    pub fn undo(&mut self) -> Result<Option<ChangeSet>> {
        Err(Refusal::not_implemented("engine::Session::undo", "§5"))
    }

    /// TODO(M0): Redo.
    pub fn redo(&mut self) -> Result<Option<ChangeSet>> {
        Err(Refusal::not_implemented("engine::Session::redo", "§5"))
    }

    /// TODO(M0): Read-only access to the design.
    pub fn database(&self) -> Result<&Database> {
        Err(Refusal::not_implemented("engine::Session::database", "§5"))
    }

    /// TODO(M0): The project's technology.
    pub fn technology(&self) -> Result<&Technology> {
        Err(Refusal::not_implemented("engine::Session::technology", "§5"))
    }

    /// TODO(M0): A summary for `project.inspect`.
    pub fn summary(&self) -> Result<ProjectSummary> {
        Err(Refusal::not_implemented("engine::Session::summary", "§5"))
    }

    /// TODO(M0): Save the project.
    pub fn save(&mut self) -> Result<Revision> {
        Err(Refusal::not_implemented("engine::Session::save", "§5"))
    }

    /// TODO(M0): Receive events from now on.
    pub fn subscribe(&mut self) -> Result<Receiver<Event>> {
        Err(Refusal::not_implemented("engine::Session::subscribe", "§5"))
    }
}
