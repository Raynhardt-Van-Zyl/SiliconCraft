//! Whether a cell that is placed for an instance is still what the instance asks for.

use std::collections::BTreeMap;

use siliconcraft_pcell::MosParams;
use siliconcraft_pdk::DeviceDef;

use super::parameters::{mos_params, sizes};
use super::{asked_cell, generate, holds, reason};
use crate::{CellId, Instance, Result, Session, ViewKind};

/// How a placed cell compares with what its instance asks for now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentState {
    /// It is the cell that would be placed today, with or without a bulk contact.
    Current,
    /// It has exactly the transistors that are asked for, of the same devices and sizes. Its other shapes are not those of
    /// this generator and this package: somebody drew or edited the cell, or it is from another version.
    SameTransistors,
    /// It is something else.
    Changed { asked: String, drawn: String },
    /// It could not be compared.
    Unknown { reason: String },
}

/// The transistors of one kind and size, by device, width and length, each a channel.
type Transistors = BTreeMap<(String, u64, u64), u64>;

/// The most kinds of transistor that a text lists.
const LISTED: usize = 4;

/// The placed cell, the cell that is asked for and the values that are asked for.
type Question = (CellId, CellId, Vec<(String, String)>);

/// Compares placed cells, each kind of question once.
pub(super) struct States<'a> {
    session: &'a Session,
    known: BTreeMap<Question, (PresentState, Option<bool>)>,
}

impl<'a> States<'a> {
    pub fn new(session: &'a Session) -> Self {
        Self { session, known: BTreeMap::new() }
    }

    /// The state of `placed` in a layout for `asked` in the schematic, and whether a generated cell that is
    /// [`PresentState::Current`] has a bulk contact.
    pub fn of(&mut self, asked: &Instance, placed: &Instance) -> (PresentState, Option<bool>) {
        let key = (placed.master, asked.master, asked.parameters.clone());
        if let Some(state) = self.known.get(&key) {
            return state.clone();
        }
        let state = self.compare(asked, placed.master).unwrap_or_else(|refusal| (PresentState::Unknown { reason: reason(refusal) }, None));
        self.known.insert(key, state.clone());
        state
    }

    fn compare(&self, asked: &Instance, drawn: CellId) -> Result<(PresentState, Option<bool>)> {
        let design = &self.session.database;
        let Some(device) = asked_cell(self.session, asked)? else {
            let name = |cell: CellId| -> Result<String> { Ok(format!("cell {:?}", design.cell(cell)?.name)) };
            let state =
                if asked.master == drawn { PresentState::Current } else { PresentState::Changed { asked: name(asked.master)?, drawn: name(drawn)? } };
            return Ok((state, None));
        };
        // Whatever else the instance sets is no matter of the layout.
        let values = sizes(device, &asked.parameters);
        let params = mos_params(device, &values, &[], true)?;
        if let Some(bulk_contact) = self.generated(device, &params, drawn)? {
            return Ok((PresentState::Current, Some(bulk_contact)));
        }
        let asked = asked_transistors(&params);
        let drawn = match self.transistors(drawn)? {
            Ok(drawn) => drawn,
            Err(reason) => return Ok((PresentState::Unknown { reason }, None)),
        };
        let state = if asked == drawn { PresentState::SameTransistors } else { PresentState::Changed { asked: text(&asked), drawn: text(&drawn) } };
        Ok((state, None))
    }

    /// If the cell holds what the generator makes now, whether that is with a bulk contact. One that the generator refuses is not
    /// generated.
    fn generated(&self, device: &DeviceDef, params: &MosParams, drawn: CellId) -> Result<Option<bool>> {
        let technology = self.session.technology()?;
        for bulk_contact in [true, false] {
            if let Ok(cell) = generate(technology, device, &MosParams { bulk_contact, ..params.clone() })
                && holds(&self.session.database, drawn, &cell.shapes)?
            {
                return Ok(Some(bulk_contact));
            }
        }
        Ok(None)
    }

    /// The transistors in a cell by itself, or why they are not known.
    fn transistors(&self, cell: CellId) -> Result<std::result::Result<Transistors, String>> {
        let design = &self.session.database;
        let Some(layout) = design.find_view(cell, ViewKind::Layout)? else {
            return Ok(Err(format!("cell {:?} has no layout", design.cell(cell)?.name)));
        };
        let extraction = self.session.extract_layout_netlist(layout)?;
        if let Some(finding) = extraction.findings().iter().find(|finding| finding.problem.may_hide_transistor()) {
            return Ok(Err(format!("a channel in cell {:?} is not understood: {}", design.cell(cell)?.name, finding.problem)));
        }
        let mut found = Transistors::new();
        for device in extraction.devices() {
            *found.entry((device.device.clone(), device.width, device.length)).or_default() += 1;
        }
        Ok(Ok(found))
    }
}

fn asked_transistors(params: &MosParams) -> Transistors {
    let channels = u64::from(params.fingers) * u64::from(params.multiplier);
    BTreeMap::from([((params.device.clone(), params.finger_width.unsigned_abs(), params.length.unsigned_abs()), channels)])
}

fn text(transistors: &Transistors) -> String {
    let count = transistors.len();
    let mut kinds: Vec<_> = transistors
        .iter()
        .take(LISTED)
        .map(|((device, width, length), channels)| {
            let channels = if *channels == 1 { "1 channel".to_owned() } else { format!("{channels} channels") };
            format!("{channels} of {device} {width} x {length}")
        })
        .collect();
    if count > LISTED {
        kinds.push(format!("{} more kinds", count - LISTED));
    }
    if kinds.is_empty() { "no transistor".to_owned() } else { kinds.join(", ") }
}
