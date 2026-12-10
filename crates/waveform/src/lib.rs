//! Waveforms: simulator output readers, measurements, derived signals and run comparison
//!
//! - Design: DESIGN_SPEC.md §4.3
//! - Milestone: M3
//!
//! **Status: architectural skeleton.** The types below are the proposed design. Every function
//! returns [`Refusal::NotImplemented`] until someone implements it: pick one, read its spec
//! section, and send a PR with tests (CONTRIBUTING.md, "Finding work").
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

pub use siliconcraft_refusal::{Refusal, Result};

/// One signal over the sweep variable.
#[derive(Debug, Clone, PartialEq)]
pub struct Signal {
    pub name: String,
    pub unit: String,
    pub values: Vec<f64>,
}

/// The output of one analysis: a sweep (time, frequency, voltage) and signals over it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WaveformSet {
    pub analysis: String,
    pub sweep: Vec<f64>,
    pub signals: Vec<Signal>,
}

/// A measurement on a waveform.
#[derive(Debug, Clone, PartialEq)]
pub enum Measurement {
    ValueAt { signal: String, at: f64 },
    Min { signal: String },
    Max { signal: String },
    Average { signal: String },
    RiseTime { signal: String, low_fraction: f64, high_fraction: f64 },
    Delay { from: String, to: String, threshold: f64 },
    Bandwidth3Db { signal: String },
}

/// TODO(M3): Read an ngspice raw file (binary or ASCII).
pub fn read_ngspice_raw(bytes: &[u8]) -> Result<Vec<WaveformSet>> {
    Err(Refusal::not_implemented("waveform::read_ngspice_raw", "§4.3"))
}

/// TODO(M3): Read a VCD file.
pub fn read_vcd(text: &str) -> Result<WaveformSet> {
    Err(Refusal::not_implemented("waveform::read_vcd", "§4.3"))
}

/// TODO(M3): Read an FST file.
pub fn read_fst(bytes: &[u8]) -> Result<WaveformSet> {
    Err(Refusal::not_implemented("waveform::read_fst", "§4.3"))
}

/// TODO(M3): Evaluate a measurement.
pub fn measure(set: &WaveformSet, measurement: &Measurement) -> Result<f64> {
    Err(Refusal::not_implemented("waveform::measure", "§4.3"))
}

/// TODO(M3): A derived signal from an expression such as `v(out)/v(in)`.
pub fn derive(set: &WaveformSet, expression: &str) -> Result<Signal> {
    Err(Refusal::not_implemented("waveform::derive", "§4.3"))
}

/// TODO(M3): Signals that differ between two runs beyond a relative tolerance.
pub fn compare(a: &WaveformSet, b: &WaveformSet, tolerance: f64) -> Result<Vec<String>> {
    Err(Refusal::not_implemented("waveform::compare", "§4.3"))
}

/// TODO(M3): Reduce a signal to at most `points` for display, keeping peaks.
pub fn decimate(signal: &Signal, sweep: &[f64], points: usize) -> Result<Signal> {
    Err(Refusal::not_implemented("waveform::decimate", "§4.3"))
}
