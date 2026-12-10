//! Circuit simulation: analysis setup and the native Rust simulator (MNA, sparse solver, Newton-Raphson)
//!
//! - Design: DESIGN_SPEC.md §10
//! - Milestone: M3-M5
//! - Reuse: ngspice is the reference engine, run through `siliconcraft-adapters`; results are compared with documented tolerances (§10.2).
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use siliconcraft_netlist::Netlist;
pub use siliconcraft_refusal::{Refusal, Result};
use siliconcraft_waveform::WaveformSet;

/// An analysis. Values are canonical decimals in base units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Analysis {
    OperatingPoint,
    DcSweep { source: String, start: String, stop: String, step: String },
    Ac { points_per_decade: u32, start_hz: String, stop_hz: String },
    Transient { step: String, stop: String },
    Noise { output: String, input_source: String, start_hz: String, stop_hz: String },
}

/// What to simulate, under which corner and temperature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimulationJob {
    pub netlist: Netlist,
    pub analyses: Vec<Analysis>,
    pub corner: Option<String>,
    pub temperature_c: String,
    pub monte_carlo_runs: Option<u32>,
}

/// The modified nodal analysis system of a circuit.
#[derive(Debug, Clone, Default)]
pub struct Mna {
    _todo: (),
}

/// A sparse matrix in compressed column form.
#[derive(Debug, Clone, Default)]
pub struct SparseMatrix {
    _todo: (),
}

/// A compact device model (BSIM4, PSP, HICUM, ...).
pub trait DeviceModel {
    /// The model's name.
    fn name(&self) -> &str;
    /// Add the device's linearised contribution at the operating point `x` to the system.
    fn stamp(&self, x: &[f64], mna: &mut Mna) -> Result<()>;
}

/// TODO(M3-M5): Run a job on the native simulator. Refuse device models it has not validated (§10.2).
pub fn simulate(job: &SimulationJob) -> Result<Vec<WaveformSet>> {
    Err(Refusal::not_implemented("spice::simulate", "§10"))
}

/// TODO(M3-M5): Build the MNA system.
pub fn build_mna(netlist: &Netlist) -> Result<Mna> {
    Err(Refusal::not_implemented("spice::build_mna", "§10"))
}

/// TODO(M3-M5): Factor a sparse matrix (LU with pivoting).
pub fn factor(matrix: &SparseMatrix) -> Result<SparseMatrix> {
    Err(Refusal::not_implemented("spice::factor", "§10"))
}

/// TODO(M3-M5): Solve the DC operating point with Newton-Raphson, gmin and source stepping.
pub fn operating_point(mna: &Mna) -> Result<Vec<f64>> {
    Err(Refusal::not_implemented("spice::operating_point", "§10"))
}

/// TODO(M3-M5): Small-signal AC analysis.
pub fn ac(mna: &Mna, frequencies: &[f64]) -> Result<WaveformSet> {
    Err(Refusal::not_implemented("spice::ac", "§10"))
}

/// TODO(M3-M5): Transient analysis with adaptive time steps.
pub fn transient(mna: &Mna, step: f64, stop: f64) -> Result<WaveformSet> {
    Err(Refusal::not_implemented("spice::transient", "§10"))
}

/// TODO(M3-M5): Explain a convergence failure: nodes, devices and iterations involved.
pub fn diagnose_convergence(mna: &Mna) -> Result<Vec<String>> {
    Err(Refusal::not_implemented("spice::diagnose_convergence", "§10"))
}
