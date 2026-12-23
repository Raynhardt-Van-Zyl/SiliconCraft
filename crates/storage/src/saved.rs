//! What a session knows of the design in its project folder, and what a save that failed says about it.
//!
//! A checked save goes on only from a design that its session has read from the folder or left there. Anything
//! else is the work of another program. After a save that failed, that can be one of two designs, because the
//! next save or load, of any program, decides what becomes of it:
//!
//! | The save failed | Opening the project gives |
//! | --- | --- |
//! | before its commit | the earlier design |
//! | at its commit, and the system reports an error but may have done it | either |
//! | after its commit, with none of the new documents in place | the new design, or the earlier one if the new contents are lost before the save is finished |
//! | after its commit, with some of them in place | the new design |
//! | after its commit, and another program changed a document before the save was finished | nothing until that document holds its earlier or its new contents again, and then as above |
//!
//! [`SavedDesign`] keeps the designs that are possible, which are never more than two: a save finds out which of
//! them is there before it changes anything.

use siliconcraft_database::{Database, Refusal, Result, Revision};

use crate::fingerprint::Fingerprint;

/// The design that a session last read from its project folder or saved there, for checked saves.
///
/// [`save_checked`](crate::save_checked) keeps it up to date, also when the save fails. The session can then go
/// on editing and save again.
#[derive(Debug, Clone)]
pub struct SavedDesign {
    /// What opening the project gives, as far as the session knows.
    design: Database,
    /// What it can give instead, after a save that failed.
    other: Option<Database>,
    /// The save that committed `design`, if that save is not finished.
    unfinished: Option<Unfinished>,
    /// Whether another program's change keeps such a save from being finished, and the project from opening.
    is_stopped: bool,
}

#[derive(Debug, Clone)]
struct Unfinished {
    journal: Fingerprint,
    /// The design from before the save.
    earlier: Database,
}

impl SavedDesign {
    /// The design of a project that was just opened.
    pub fn new(design: Database) -> Self {
        Self { design, other: None, unfinished: None, is_stopped: false }
    }

    /// The revision that opening the project gives, unless another program has saved it since. After a save that
    /// failed this is the new revision if the design is committed all the same, and otherwise the earlier one. It
    /// is also the earlier one if the save could not find out, or if another program's change keeps the project
    /// from opening.
    pub fn revision(&self) -> Result<Revision> {
        self.design.revision()
    }

    /// Whether the project opens, as far as the session knows. It does not while another program's change keeps a
    /// committed save of this session from being finished.
    pub fn opens(&self) -> bool {
        !self.is_stopped
    }

    /// The designs that are this session's own work if they are in the folder.
    pub(crate) fn known(&self) -> impl Iterator<Item = &Database> {
        [&self.design].into_iter().chain(&self.other)
    }

    /// Whether the last save left nothing to be done.
    pub(crate) fn is_settled(&self) -> bool {
        self.other.is_none() && self.unfinished.is_none()
    }

    /// The folder holds this design and nothing of an interrupted save.
    pub(crate) fn settle(&mut self, design: &Database) {
        *self = Self::new(design.clone());
    }

    /// A save of `design` failed after its commit. If it is `final`, some of its documents are in place, and it can
    /// no longer be undone.
    pub(crate) fn commit(&mut self, design: &Database, journal: Fingerprint, is_final: bool) {
        let earlier = std::mem::replace(&mut self.design, design.clone());
        self.other = (!is_final).then(|| earlier.clone());
        self.unfinished = Some(Unfinished { journal, earlier });
    }

    /// The committed save, if one is not finished, stays so until a person has dealt with what another program changed.
    /// Until then the project does not open, so its design does not count as saved.
    pub(crate) fn stop(&mut self) {
        if let Some(Unfinished { earlier, .. }) = self.unfinished.take() {
            self.other = Some(std::mem::replace(&mut self.design, earlier));
            self.is_stopped = true;
        }
    }

    /// A save of `design` failed, and either design can turn out to be the one in the folder.
    pub(crate) fn leave_open(&mut self, design: &Database) {
        self.other = Some(design.clone());
    }

    /// The journal of an unfinished save of this very design.
    pub(crate) fn journal_of(&self, design: &Database) -> Option<Fingerprint> {
        self.unfinished.as_ref().filter(|_| self.design == *design).map(|unfinished| unfinished.journal)
    }

    /// Whether it is open if this design is in the folder.
    pub(crate) fn is_open(&self, design: &Database) -> bool {
        self.other.as_ref() == Some(design)
    }
}

/// What a file error means for the design that was to be saved. It says what the project folder holds, and what
/// to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    NothingSaved,
    /// An earlier save was interrupted, and finishing it failed.
    EarlierSaveFirst,
    Committed,
    Unknown,
}

impl Outcome {
    /// Add what became of the design to a file error. Every other refusal says so itself.
    pub(crate) fn explain(self, what: &'static str, refusal: Refusal) -> Refusal {
        let Refusal::Io { reason, .. } = refusal else { return refusal };
        let outcome = match self {
            Self::NothingSaved => "nothing was saved, and the project has the design from before. Save again once this is solved",
            Self::EarlierSaveFirst => "nothing was saved, because an interrupted save has to be finished first. Save again once this is solved",
            Self::Committed => "the design is saved all the same, but the save is not finished. To finish it, save again or open the project",
            Self::Unknown => "it is not known whether the design was saved. Save again to make sure",
        };
        Refusal::io(what, format!("{reason}; {outcome}."))
    }
}
