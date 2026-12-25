//! Whether a cell that is placed for an instance is still what the instance asks for.

use std::collections::BTreeMap;

use siliconcraft_pcell::MosParams;
use siliconcraft_pdk::DeviceDef;

use super::parameters::{mos_params, sizes};
use super::{Limits, asked_cell, generate, holds};
use crate::{CellId, Instance, Refusal, Result, Session, ViewKind, quoted, short_reason};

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
    limits: Limits,
    known: BTreeMap<Question, (PresentState, Option<bool>)>,
    /// The transistors in each cell that was looked into, or why they are not known.
    drawn: BTreeMap<CellId, std::result::Result<Transistors, String>>,
    /// How many shapes were generated.
    shapes: usize,
    /// How many shapes and placed cells are in the cells of `drawn`.
    compared: u128,
}

impl<'a> States<'a> {
    pub fn new(session: &'a Session, limits: Limits) -> Self {
        Self { session, limits, known: BTreeMap::new(), drawn: BTreeMap::new(), shapes: 0, compared: 0 }
    }

    /// The state of `placed` in a layout for `asked` in the schematic, and whether a generated cell that is
    /// [`PresentState::Current`] has a bulk contact.
    pub fn of(&mut self, asked: &Instance, placed: &Instance) -> (PresentState, Option<bool>) {
        let key = (placed.master, asked.master, asked.parameters.clone());
        if let Some(state) = self.known.get(&key) {
            return state.clone();
        }
        let state = self.compare(asked, placed.master).unwrap_or_else(|refusal| (PresentState::Unknown { reason: short_reason(refusal) }, None));
        self.known.insert(key, state.clone());
        state
    }

    fn compare(&mut self, asked: &Instance, drawn: CellId) -> Result<(PresentState, Option<bool>)> {
        let design = &self.session.database;
        let Some(device) = asked_cell(self.session, asked)? else {
            let name = |cell: CellId| -> Result<String> { Ok(format!("cell {}", cell_name(&design.cell(cell)?.name))) };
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
        let found = self.drawn.remove(&drawn).unwrap_or_else(|| self.transistors(drawn).map_err(short_reason));
        let state = match &found {
            Ok(found) if *found == asked => PresentState::SameTransistors,
            Ok(found) => PresentState::Changed { asked: text(&asked), drawn: text(found) },
            Err(reason) => PresentState::Unknown { reason: reason.clone() },
        };
        self.drawn.insert(drawn, found);
        Ok((state, None))
    }

    /// If the cell holds what the generator makes now, whether that is with a bulk contact. One that the generator refuses is not
    /// generated.
    fn generated(&mut self, device: &DeviceDef, params: &MosParams, drawn: CellId) -> Result<Option<bool>> {
        let technology = self.session.technology()?;
        for bulk_contact in [true, false] {
            if self.shapes > self.limits.shapes {
                return Err(too_many(format!("the transistors that they ask for have more than {} shapes", self.limits.shapes)));
            }
            let Ok(cell) = generate(technology, device, &MosParams { bulk_contact, ..params.clone() }) else { continue };
            self.shapes += cell.shapes.len();
            if holds(&self.session.database, drawn, &cell.shapes)? {
                return Ok(Some(bulk_contact));
            }
        }
        Ok(None)
    }

    /// The transistors in a cell by itself.
    fn transistors(&mut self, cell: CellId) -> Result<Transistors> {
        const WHAT: &str = "engine::Session::place_layouts";
        let design = &self.session.database;
        let name = cell_name(&design.cell(cell)?.name);
        let layout = design.find_view(cell, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid(WHAT, format!("cell {name} has no layout")))?;
        // Each of many cells can place one large cell in an array, which is little in a file and takes seconds to look into.
        let most = self.limits.compared as u128;
        if self.compared <= most {
            self.compared = self.compared.saturating_add(design.placed_count(layout)?);
        }
        if self.compared > most {
            return Err(too_many(format!("the cells that are there have more than {most} shapes and placed cells")));
        }
        let extraction = self.session.extract_layout_netlist(layout)?;
        if let Some(finding) = extraction.findings().iter().find(|finding| finding.problem.may_hide_transistor()) {
            return Err(Refusal::unsupported(WHAT, format!("a channel in cell {name} is not understood: {}", finding.problem)));
        }
        let mut found = Transistors::new();
        for device in extraction.devices() {
            *found.entry((device.device.clone(), device.width, device.length)).or_default() += 1;
        }
        Ok(found)
    }
}

fn too_many(why: String) -> Refusal {
    Refusal::unsupported("engine::Session::place_layouts", format!("{why}, too many to compare all in one call; name fewer instances"))
}

/// A name in quotes. One that no schematic could use is cut, because many cells can have the same one in their report.
fn cell_name(name: &str) -> String {
    if name.len() <= siliconcraft_schematic::MAX_NAME { format!("{name:?}") } else { quoted(name) }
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
