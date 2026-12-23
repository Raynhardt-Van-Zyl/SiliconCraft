//! A transaction in the making, tried on a copy of the design.

use siliconcraft_database::{Database, Revision};

use super::{Command, Created, Origin, Refusal, Result, Touched, Transaction};

#[cfg(test)]
mod tests;

/// A transaction in the making, tried on a copy of the design as it grows. It hands out the ids of the
/// objects its commands create, so that a later command can name them, and shows the design they lead to.
///
/// Commit it to the database it was made from, at the same revision: only then are the ids those that
/// [`Draft::run`] returned. The commit runs the same commands on the same state, and ids come from a
/// counter in the design.
#[derive(Debug, Clone)]
pub struct Draft {
    base: Revision,
    design: Database,
    commands: Vec<Command>,
    refused: bool,
}

impl Draft {
    /// An empty draft on the current state of the database. It shares everything with it, and a command copies
    /// only what it changes.
    pub fn new(database: &Database) -> Result<Self> {
        Ok(Self { base: database.revision()?, design: database.clone(), commands: Vec::new(), refused: false })
    }

    /// Runs a command on the copy and returns what it created. The copy is not copied again, and a refused
    /// command may have run in part, so after a refusal the draft can only be dropped.
    pub fn run(&mut self, command: Command) -> Result<Vec<Created>> {
        self.check_usable("commands::Draft::run")?;
        let mut touched = Touched::default();
        // Set first, so that no way out of a refused command leaves the draft usable.
        self.refused = true;
        command.apply(&mut self.design, &mut touched)?;
        self.refused = false;
        self.commands.push(command);
        Ok(touched.created)
    }

    /// The design with the commands so far.
    pub fn design(&self) -> &Database {
        &self.design
    }

    /// The commands so far as one transaction, written against the revision the draft was made at.
    pub fn into_transaction(self, label: String, origin: Origin) -> Result<Transaction> {
        self.check_usable("commands::Draft::into_transaction")?;
        Ok(Transaction { label, origin, base: self.base, commands: self.commands })
    }

    fn check_usable(&self, what: &'static str) -> Result<()> {
        if self.refused { Err(Refusal::invalid(what, "a command of this draft was refused, so the draft cannot be used")) } else { Ok(()) }
    }
}
