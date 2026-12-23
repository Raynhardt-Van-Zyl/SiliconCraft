//! The circuits of the comparison. Each is described once, in the native solver's own types, and both
//! programs get their input from that description.

use siliconcraft_spice::{AcStimulus, FrequencyGrid, InitialCondition, Source, SourceKind, SourceValue};

/// A circuit and what is simulated: the operating point if there is a source, and what `ac` and `stop`
/// ask for.
#[derive(Debug, Clone)]
pub struct Circuit {
    /// In lower case, and the title of the results.
    pub name: String,
    /// `R`, `C`, `L` and `X` lines, `.param` and `.subckt`, in a syntax that both programs read.
    pub elements: String,
    pub sources: Vec<Source>,
    pub start: Start,
    pub ac: Option<FrequencyGrid>,
    /// The stop time of a transient analysis.
    pub stop: Option<f64>,
    /// Whether ngspice gets the tolerances of `deck::Settings` and not its own.
    pub tight: bool,
    /// The nets whose voltage can jump, as every current of a voltage source can: only inductors and current
    /// sources lead from them to ground.
    pub jumping: &'static [&'static str],
}

/// How a transient starts.
#[derive(Debug, Clone, PartialEq)]
pub enum Start {
    OperatingPoint,
    /// Every capacitor and inductor has its value here: `ic=` on the elements and `uic` for ngspice.
    Elements(Vec<InitialCondition>),
    /// These capacitors, which go from a net to ground, are held at a voltage, and the others are at rest:
    /// `.ic v(net)=` for ngspice. Each has the element, the net and the voltage.
    Nets(Vec<(String, String, f64)>),
}

impl Circuit {
    pub fn new(name: impl Into<String>, elements: &str, sources: Vec<Source>) -> Self {
        Self { name: name.into(), elements: elements.into(), sources, start: Start::OperatingPoint, ac: None, stop: None, tight: true, jumping: &[] }
    }

    fn ac(self, start_hz: f64, stop_hz: f64) -> Self {
        Self { ac: Some(FrequencyGrid::Decade { points_per_decade: 10, start_hz, stop_hz }), ..self }
    }

    pub fn until(self, stop: f64) -> Self {
        Self { stop: Some(stop), ..self }
    }

    pub fn from(self, values: &[(&str, f64)]) -> Self {
        let values = values.iter().map(|(element, value)| InitialCondition { element: (*element).into(), value: *value });
        Self { start: Start::Elements(values.collect()), ..self }
    }

    /// The native solver refuses an operating point without a source, where every value is 0.
    pub fn has_operating_point(&self) -> bool {
        !self.sources.is_empty()
    }

    pub fn initial(&self) -> Vec<InitialCondition> {
        match &self.start {
            Start::OperatingPoint => Vec::new(),
            Start::Elements(values) => values.clone(),
            Start::Nets(nets) => nets.iter().map(|(element, _, value)| InitialCondition { element: element.clone(), value: *value }).collect(),
        }
    }
}

pub fn source(name: &str, plus: &str, minus: &str, value: SourceValue) -> Source {
    let kind = if name.starts_with('V') { SourceKind::Voltage } else { SourceKind::Current };
    Source { name: name.into(), kind, plus: plus.into(), minus: minus.into(), value, ac: None }
}

pub fn dc(name: &str, plus: &str, minus: &str, value: f64) -> Source {
    source(name, plus, minus, SourceValue::Dc(value))
}

pub fn with_ac(source: Source, magnitude: f64, phase_degrees: f64) -> Source {
    Source { ac: Some(AcStimulus { magnitude, phase_degrees }), ..source }
}

/// From one level to another at `delay`, once.
fn step(from: f64, to: f64, delay: f64, rise: f64) -> SourceValue {
    SourceValue::PiecewiseLinear(vec![(0.0, from), (delay, from), (delay + rise, to)])
}

/// `times` are the delay, rise, width, fall and period, which is infinite for a single pulse.
pub fn pulse(initial: f64, pulsed: f64, times: [f64; 5]) -> SourceValue {
    let [delay, rise, width, fall, period] = times;
    SourceValue::Pulse { initial, pulsed, delay, rise, width, fall, period: period.is_finite().then_some(period) }
}

pub const ONCE: f64 = f64::INFINITY;

fn sine(offset: f64, amplitude: f64, frequency_hz: f64, delay: f64) -> SourceValue {
    SourceValue::Sine { offset, amplitude, frequency_hz, delay }
}

/// A chain of stages from net `n0`, each with one element in series and one to ground.
fn ladder(stages: usize, [series, series_value]: [&str; 2], [shunt, shunt_value]: [&str; 2]) -> String {
    (1..=stages).map(|n| format!("{series}{n} n{} n{n} {series_value}\n{shunt}{n} n{n} 0 {shunt_value}\n", n - 1)).collect()
}

/// The circuits made by hand.
#[rustfmt::skip]
pub fn made() -> Vec<Circuit> {
    let linear = |points, start_hz, stop_hz| Some(FrequencyGrid::Linear { points, start_hz, stop_hz });
    let mut list = vec![
        // Without storage.
        Circuit::new("divider", "R1 in out 3k\nR2 out 0 1k", vec![with_ac(dc("V1", "in", "0", 10.0), 2.0, -30.0)]).ac(1.0, 1e6),
        Circuit::new("bridge", "R1 top left 1.2k\nR2 top right 820\nR3 left 0 2.7k\nR4 right 0 3.3k\nR5 left right 470",
            vec![with_ac(dc("V1", "top", "0", 5.0), 1.0, 0.0), with_ac(dc("I1", "left", "right", 1.5e-3), 1e-3, 120.0)]).ac(1.0, 1e3),
        // A conductance to ground of 1e-12 S at the middle, which some simulators add, would take a third of its voltage.
        Circuit::new("divider of two teraohm", "R1 in out 1T\nR2 out 0 1T", vec![dc("V1", "in", "0", 1.0)]),
        Circuit::new("scale factors", "RS in a 1K\nRL a 0 2700000M\nR1 a out 1MEG\nR2 out 0 470K\nC1 out 0 2.2P\nR3 out x 1.5E3\nC2 x 0 100f\nR4 out out 10\nC3 x x 1u",
            vec![with_ac(dc("V1", "in", "0", -2.5), 1.0, 0.0)]).ac(1e3, 1e9),
        // One time constant.
        Circuit::new("rc step", "R1 in out 1k\nC1 out 0 1n", vec![with_ac(source("V1", "in", "0", step(0.0, 1.0, 1e-6, 1e-7)), 1.0, 0.0)])
            .ac(1e2, 1e8).until(1e-5),
        Circuit { ac: Some(FrequencyGrid::Octave { points_per_octave: 3, start_hz: 1e5, stop_hz: 1e5 * 1024.0 }),
            ..Circuit::new("rl step", "R1 in out 50\nL1 out 0 10u", vec![with_ac(source("V1", "in", "0", step(-1.0, 2.0, 2e-7, 1e-8)), 1.0, 45.0)]).until(2e-6) },
        // Second order.
        Circuit { ac: linear(5, 0.0, 1e6),
            ..Circuit::new("parallel rlc fed by a current", "R1 out 0 2k\nR2 out a 5\nL1 a 0 1m\nC1 out 0 1n",
                vec![with_ac(source("I1", "0", "out", step(0.0, 1e-3, 1e-6, 1e-7)), 1e-3, 0.0)]).until(4e-5) },
        Circuit { ac: linear(21, 1.5e5, 1.7e5),
            ..Circuit::new("resonance with a quality of 100", "R1 in a 10\nL1 a b 1m\nC1 b 0 1n", vec![with_ac(dc("V1", "in", "0", 0.0), 1.0, 0.0)]) },
        // The shapes of the sources.
        Circuit::new("pulse train", "R1 in out 10k\nC1 out 0 10p\nR2 out 0 40k",
            vec![source("V1", "in", "0", pulse(0.2, 1.8, [3e-7, 5e-8, 4e-7, 1.5e-7, 1e-6]))]).until(5e-6),
        Circuit::new("pulse that fills its period", "R1 in out 1k\nC1 out 0 100p",
            vec![source("V1", "in", "0", pulse(-1.0, 1.0, [0.0, 2e-7, 3e-7, 5e-7, 1e-6]))]).until(2.6e-6),
        Circuit::new("one pulse without a delay", "R1 in out 1k\nC1 out 0 100p", vec![source("V1", "in", "0", pulse(3.3, 0.0, [0.0, 2e-8, 3e-7, 4e-8, ONCE]))])
            .until(1e-6),
        Circuit::new("pulse without a width", "R1 in out 1k\nC1 out 0 100p", vec![source("V1", "in", "0", pulse(0.0, 1.0, [1e-7, 1e-7, 0.0, 2e-7, 5e-7]))])
            .until(1.5e-6),
        Circuit::new("edges of a picosecond in ten microseconds", "R1 in out 1k\nC1 out 0 1n",
            vec![source("V1", "in", "0", pulse(0.0, 1.0, [1e-6, 1e-12, 3e-6, 1e-12, 6e-6]))]).until(1e-5),
        Circuit::new("piecewise linear", "R1 in out 1k\nC1 out 0 1n\nL1 out end 100u\nR2 end 0 300",
            vec![source("V1", "in", "0", SourceValue::PiecewiseLinear(vec![(0.0, 0.5), (1e-6, 0.5), (1.5e-6, 2.0), (4e-6, -1.0), (4.2e-6, -1.0), (7e-6, 0.0)]))])
            .until(1e-5),
        Circuit::new("sine after a delay", "R1 in out 1k\nC1 out 0 1n",
            vec![with_ac(source("V1", "in", "0", sine(0.5, 1.0, 2e5, 1.3e-6)), 1.0, 90.0)]).ac(1e4, 1e6).until(2e-5),
        Circuit::new("sine near a resonance", "R1 in a 100\nL1 a b 1m\nC1 b 0 1n", vec![source("V1", "in", "0", sine(0.0, 1.0, 1.5e5, 0.0))]).until(5e-5),
        Circuit::new("several sources", "R1 a out 1k\nR2 b out 2.2k\nR3 c out 4.7k\nC1 out 0 220p\nC2 c 0 100p\nR4 out 0 10k",
            vec![with_ac(source("V1", "a", "0", pulse(0.0, 1.0, [2e-7, 1e-8, 5e-7, 1e-8, 1.3e-6])), 1.0, 0.0),
                 with_ac(source("V2", "b", "0", sine(0.0, 0.5, 1e6, 4e-7)), 0.5, -200.0),
                 with_ac(source("I1", "0", "c", SourceValue::PiecewiseLinear(vec![(0.0, 1e-4), (1e-6, 5e-4), (3e-6, -2e-4)])), 1e-4, 300.0)])
            .ac(1e4, 1e8).until(4e-6),
        Circuit::new("floating voltage sources", "R1 a 0 1k\nC1 a 0 1n\nR2 b c 2k\nC2 c 0 470p\nR3 d 0 5k\nC3 b d 100p",
            vec![with_ac(source("V1", "b", "a", step(1.0, 3.0, 5e-7, 1e-7)), 1.0, 10.0), with_ac(dc("V2", "d", "c", -0.7), 0.2, 0.0),
                 with_ac(source("I1", "0", "a", pulse(0.0, 1e-3, [2e-6, 1e-7, 1e-6, 1e-7, ONCE])), 1e-3, 360.0)])
            .ac(1e3, 1e8).until(1e-5),
        // Signals that jump at the corners of a source.
        Circuit::new("source across a capacitor", "C1 in 0 1n\nR1 in 0 1k\nR2 in out 100\nC2 out 0 200p",
            vec![source("V1", "in", "0", pulse(0.0, 1.0, [2e-7, 1e-7, 3e-7, 2e-7, 1e-6]))]).until(2e-6),
        Circuit::new("sine across a capacitor", "C1 in 0 1n\nR1 in 0 1k", vec![source("V1", "in", "0", sine(0.0, 1.0, 1e6, 0.0))]).until(3e-6),
        // Its state is given by the source, and ngspice stops with "timestep too small" when it gets tight tolerances.
        Circuit { tight: false, jumping: &["v(a)", "v(b)"], ..Circuit::new("current into an inductor", "L1 b 0 1u\nR1 a b 50\nC1 a b 100p",
            vec![source("I1", "0", "a", pulse(0.0, 1e-2, [1e-7, 5e-8, 2e-7, 1e-7, 6e-7]))]).until(1.5e-6) },
        // Initial values.
        Circuit::new("discharge", "R1 a 0 1k\nC1 a 0 1n", vec![]).from(&[("C1", 2.5)]).until(8e-6),
        Circuit::new("ringing from initial values", "R1 a b 100\nL1 b 0 1m\nC1 a 0 1n", vec![]).from(&[("C1", 1.0), ("L1", 5e-4)]).until(3e-5),
        Circuit::new("initial values with a source", "R1 in a 1k\nC1 a b 1n\nR2 b 0 2k\nL1 b c 1m\nR3 c 0 500\nC2 c 0 220p\nC3 a 0 470p",
            vec![source("V1", "in", "0", step(1.0, 2.0, 3e-6, 1e-7))]).from(&[("C1", 3.0), ("L1", 1e-3), ("C2", -0.5), ("C3", 0.0)]).until(1e-5),
        Circuit { start: Start::Nets(vec![("C1".into(), "a".into(), 3.0)]),
            ..Circuit::new("one held capacitor", "R1 in a 1k\nC1 a 0 1n\nR2 a b 1k\nC2 b 0 1n\nL1 b c 100u\nR3 c 0 2k", vec![dc("V1", "in", "0", 1.0)]).until(1e-5) },
        // Larger ones.
        Circuit::new("subcircuits with parameters", ".param rs=500 cs={2*110p}\nX1 in mid stage r={rs}\nX2 mid out stage r=1k\nR9 out 0 10k\n.subckt stage a b r=1\nR1 a m {r}\nL1 m b 10u\nC1 b 0 {cs}\n.ends",
            vec![with_ac(source("V1", "in", "0", step(0.0, 1.0, 1e-7, 1e-8)), 1.0, 0.0)]).ac(1e4, 1e8).until(3e-6),
        Circuit::new("wire of an integrated circuit", &ladder(12, ["R", "25"], ["C", "2f"]),
            vec![with_ac(source("V1", "n0", "0", step(0.0, 0.8, 1e-11, 5e-12)), 1.0, 0.0)]).ac(1e8, 1e12).until(1e-10),
        Circuit::new("lc ladder", &(ladder(4, ["L", "250n"], ["C", "100p"]) + "RS in n0 50\nRL n4 0 50"),
            vec![with_ac(source("V1", "in", "0", step(0.0, 2.0, 1e-8, 1e-8)), 1.0, 0.0)]).ac(1e5, 1e8).until(2e-7),
        Circuit::new("coupled rc trees",
            "RA src a1 200\nCA1 a1 0 5f\nRA2 a1 a2 150\nCA2 a2 0 8f\nRA3 a1 a3 300\nCA3 a3 0 4f\nRB 0 b1 400\nCB1 b1 0 5f\nRB2 b1 b2 150\nCB2 b2 0 8f\nRB3 b1 b3 300\nCB3 b3 0 4f\nCX1 a1 b1 3f\nCX2 a2 b2 6f\nCX3 a3 b3 2f",
            vec![with_ac(source("V1", "src", "0", pulse(0.0, 1.0, [1e-11, 2e-11, 1e-10, 2e-11, ONCE])), 1.0, 0.0)]).ac(1e8, 1e12).until(3e-10),
    ];
    for (name, ohms) in [("rings", 200.0), ("is critically damped", 2000.0), ("creeps", 6000.0)] {
        list.push(Circuit::new(format!("series rlc that {name}"), &format!("R1 in a {ohms}\nL1 a out 1m\nC1 out 0 1n"),
            vec![with_ac(source("V1", "in", "0", step(0.0, 1.0, 1e-6, 1e-7)), 1.0, 0.0)]).ac(1e3, 1e7).until(3e-5));
    }
    list
}

/// A linear congruential generator, so that every run has the same circuits.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        // The low bits repeat soon.
        (self.0 >> 33) as usize % limit
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    /// A preferred number in some decades above `smallest`.
    fn value(&mut self, smallest: f64, decades: usize) -> f64 {
        let number = [1.0, 1.5, 2.2, 3.3, 4.7, 6.8][self.below(6)];
        number * smallest * 10f64.powi(self.below(decades) as i32)
    }

    /// Between `-size` and `size`.
    fn level(&mut self, size: f64) -> f64 {
        size * (self.below(21) as f64 - 10.0) / 10.0
    }

    /// Between two numbers of thousandths of the stop time.
    fn time(&mut self, least: usize, most: usize) -> f64 {
        RANDOM_STOP * (least + self.below(most - least)) as f64 / 1000.0
    }

    /// `delays` says whether a sine may start late.
    fn shape(&mut self, size: f64, delays: bool) -> SourceValue {
        let [low, high] = [self.level(size), self.level(size) + 0.05 * size];
        match self.below(4) {
            0 => SourceValue::Dc(high),
            1 => {
                let [delay, rise, width, fall] = [self.time(0, 200), self.time(1, 50), self.time(50, 300), self.time(1, 50)];
                let period = rise + width + fall + self.time(0, 300);
                pulse(low, high, [delay, rise, width, fall, if self.chance(70) { period } else { ONCE }])
            }
            2 => {
                let mut points = vec![(0.0, low)];
                let mut time = 0.0;
                for _ in 0..2 + self.below(5) {
                    time += self.time(10, 250);
                    points.push((time, self.level(size)));
                }
                SourceValue::PiecewiseLinear(points)
            }
            _ => {
                let delay = if self.chance(50) && delays { self.time(1, 300) } else { 0.0 };
                sine(low, high, (1 + self.below(60)) as f64 / 10.0 / RANDOM_STOP, delay)
            }
        }
    }
}

const RANDOM_STOP: f64 = 1e-5;

/// Connected circuits of up to 7 nets with every kind of element and source, always the same for a seed.
///
/// Each net is tied to an earlier one by a resistor, a voltage source, or a resistor and an inductor in
/// series, and to ground by a larger resistor. So there is always a DC path to ground and never a loop of
/// voltage sources and inductors.
///
/// The values keep every time constant above about 50 of the longest steps of ngspice, 0.5 ns, or ngspice
/// would not agree with itself. The sine of a voltage source starts at time 0: where one starts later across a
/// capacitor, the trapezoidal rule of ngspice rings, see `ngspice_defines_some_things_in_another_way`.
pub fn random(count: usize, seed: u64) -> Vec<Circuit> {
    let mut random = Random(seed);
    (0..count)
        .map(|number| {
            let held = random.chance(30);
            let mut elements = String::new();
            let mut sources = Vec::new();
            let mut initial = Vec::new();
            let net = |index: usize| if index == 0 { "0".to_owned() } else { format!("n{index}") };
            let nets = 2 + random.below(4);
            // The nets that voltage sources and capacitors join: held capacitors may not form a loop there.
            let mut group: Vec<usize> = (0..=nets).collect();
            let mut join = |a: usize, b: usize| {
                let [from, to] = [group[a], group[b]];
                group.iter_mut().filter(|group| **group == from).for_each(|group| *group = to);
                from != to
            };
            for index in 1..=nets {
                let other = random.below(index);
                let [this, earlier] = [net(index), net(other)];
                match random.below(100) {
                    0..20 => {
                        join(index, other);
                        sources.push(source(&format!("V{index}"), &this, &earlier, random.shape(2.0, false)));
                    }
                    20..45 => {
                        elements.push_str(&format!(
                            "R{index} {this} m{index} {:e}\nL{index} m{index} {earlier} {:e}\n",
                            random.value(1e3, 1),
                            random.value(1e-3, 1)
                        ));
                        initial.push((format!("L{index}"), random.below(9) as f64 * 1e-3 - 4e-3));
                    }
                    _ => elements.push_str(&format!("R{index} {this} {earlier} {:e}\n", random.value(1e3, 1))),
                }
                elements.push_str(&format!("RL{index} {this} 0 {:e}\n", random.value(2e3, 1)));
            }
            for index in 1..=nets {
                let other = if random.chance(60) { 0 } else { random.below(index) };
                if random.chance(80) && (join(index, other) || !held) {
                    elements.push_str(&format!("C{index} {} {} {:e}\n", net(index), net(other), random.value(1e-10, 2)));
                    initial.push((format!("C{index}"), random.below(9) as f64 * 0.5 - 2.0));
                }
            }
            for extra in 0..random.below(3) {
                let [a, b] = [random.below(nets + 1), random.below(nets + 1)];
                if a != b {
                    elements.push_str(&format!("RX{extra} {} {} {:e}\n", net(a), net(b), random.value(1e3, 1)));
                }
            }
            for extra in 0..2 {
                let [a, b] = [random.below(nets + 1), random.below(nets + 1)];
                if a != b && (sources.is_empty() || random.chance(40)) {
                    sources.push(source(&format!("I{extra}"), &net(a), &net(b), random.shape(2e-3, true)));
                }
            }
            if sources.is_empty() {
                sources.push(source("I9", "0", "n1", random.shape(2e-3, true)));
            }
            // Something has to change over time.
            while !held && sources.iter().all(|source| matches!(source.value, SourceValue::Dc(_))) {
                let size = if sources[0].kind == SourceKind::Voltage { 2.0 } else { 2e-3 };
                sources[0].value = random.shape(size, false);
            }
            for source in &mut sources {
                let size = if source.kind == SourceKind::Voltage { 1.0 } else { 1e-3 };
                source.ac =
                    Some(AcStimulus { magnitude: size * (1 + random.below(20)) as f64 / 10.0, phase_degrees: random.below(720) as f64 - 360.0 });
            }
            let circuit = Circuit::new(format!("random {number}"), &elements, sources).ac(1e3, 1e8).until(RANDOM_STOP);
            if held { circuit.from(&initial.iter().map(|(name, value)| (name.as_str(), *value)).collect::<Vec<_>>()) } else { circuit }
        })
        .collect()
}
