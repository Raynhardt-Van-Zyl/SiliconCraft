//! Whether a testbench still means the same to ngspice after it was read and written, after its parameters were
//! resolved, and after it was flattened. The build servers have no ngspice. To run this, put the command that starts it
//! into `NGSPICE_COMMAND`, with blanks between its words, for example
//!
//! ```text
//! NGSPICE_COMMAND="wsl.exe -d Ubuntu-24.04 -- timeout 20 ngspice" cargo test -p siliconcraft-netlist --test installed_ngspice -- --ignored
//! ```
#![allow(clippy::expect_used, clippy::panic)] // The helpers are test code, but Clippy only sees that in a #[test].

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use siliconcraft_netlist::{Dialect, Netlist, Result, flatten, parse, resolve_parameters, write};
use siliconcraft_waveform::{Quantity, Values, WaveformSet, read_ngspice_raw};

/// Each testbench has a circuit `top` in the instance `X0`. No device in a circuit that an instance multiplies has an
/// `m` of its own, because ngspice 42 does not multiply the two, as the documentation of `flatten` says.
const TESTBENCHES: [(&str, &str); 7] = [
    (
        "operating point",
        "\
.param v=1.8 r=2k
.global VDD!
.model rm r (rsh=100)
.subckt cell a b w=1u
.model rm r (rsh={w*1e8} , tc1 = 0)
R1 a n rm l=10u w={w}
R2 n vdd! 1k
I1 b n 1u
V1 n k {w*1e5}
R3 k 0 {r}
.ends
.subckt top in out
X1 in out cell
X2 in out cell w=3u m=3
R1 in out rm l=20u w=1u
R2 out 0 5k
I1 out 0 3u m=2
.ends
X0 a b top
Vdd vdd! 0 v
V1 a 0 dc = '2*v' ac 1
V2 c 0 PULSE 3 4 1n
V3 d 0 SIN(1 1 1k 0 0 90)
V4 e 0
V5 f 0 PWL(1n 7 2n 8)
V6 g 0 EXP(5 6 1n)
.op",
    ),
    (
        "nested sweep",
        "\
.subckt top a b
R1 a n 1k
R2 n b 2k
I1 0 n {i}
.param i=1m
.ends
X0 a b top
V1 a 0 AC 3 DC 1
V2 b 0 5
.DC V1 0 1 {1/4} V2 -1 1 0.5",
    ),
    (
        "frequency response",
        "\
.param f=1meg angle=45
.subckt top in out
R1 in out 1k
C1 out 0 {1/(6.25*f)}
C2 out x 0.0123434f
R2 x 0 1e12
.ends
X0 a b top
V1 a 0 1 ac = {2*1},angle
I1 0 b ac
.ac Dec 5 1k {f}",
    ),
    (
        "transient with every function",
        "\
.param lo=0.2 t=1u
.subckt top a b c d e
V1 a 0 PULSE( lo 1 't/10' 10n 20n 0.2u t)
V2 b 0 0.5 SIN(0.5 0.4 2meg 0.3u 1e6 30)
V3 c 0 EXP(0,1,0.1u,50n,0.6u,80n)
V4 d 0 PWL 0,0 0.1u,1 0.3u,{lo} 0.4u,0 r = 0.1u td=50n
I1 0 e PWL(0 0 0.5u 1m 1u 0) m=2
R1 e 0 1k
.ends
X0 a b c d e top
R1 a 0 1k
.tran 5n 2u 0 5n",
    ),
    (
        "transient with defaults",
        "\
.subckt top a b c d
V1 a 0 PULSE(0 1)
V2 b 0 SIN(0 1)
V3 c 0 EXP(0 1 0.1u)
V4 d 0 PULSE(0 1 0 0 0 0.3u 0)
.ends
X0 a b c d top
.tran 10n 1u",
    ),
    (
        "initial conditions and very small values",
        "\
.param v=1.5
.subckt top a
C1 a x 0.0123434f
R1 x 0 1e12
C2 a 0 0.000000000000001234567890123456789012
R2 a 0 1e11
.ends
X0 a top
R1 a 0 1e13
.ic v(a)=v V ( x0.x ) = {v/3}
.tran 1u 0.3m UIC
.options reltol=1e-5 method = gear",
    ),
    (
        "binned transistors",
        "\
.model other nmos (level=14 version=4.8.2 vth0=0.5)
.model nch nmos level=14 version=4.8.2 vth0=1.1
.subckt cell d g l=1u shift=0
.model nch.1 nmos(level=14 version=4.8.2 vth0={0.4+shift} lmin=0.5u lmax=2u wmin=0.1u wmax=100u)
.model nch.2 nmos(level=14 version=4.8.2 vth0=0.8 lmin=2u lmax=20u wmin=0.1u wmax=100u)
M1 d g 0 0 NCH w=2u l={l}
M2 d g 0 0 other w=1u l=1u
.ends
.subckt top vdd g
R1 vdd a 10k
R2 vdd b 10k
R3 vdd c 10k
R4 vdd d 10k
X1 a g cell
X2 b g cell l=5u
X3 c g cell shift=0.1 m=2
M1 d g 0 0 nch w=2u l=1u
.ends
X0 vdd g top
V1 vdd 0 1.8
V2 g 0 1.2
.temp 85
.nodeset v(x0.a)=0.1
.op",
    ),
];

/// The voltages ngspice gives for a testbench, each by its name.
fn simulate(text: &str) -> Vec<WaveformSet> {
    let command = std::env::var("NGSPICE_COMMAND").expect("NGSPICE_COMMAND is not set");
    let mut words = command.split_whitespace();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("netlist ngspice {} {number}", std::process::id()));
    fs::create_dir_all(&folder).expect("a folder");
    fs::write(folder.join("deck.cir"), text).expect("a deck");
    let run =
        Command::new(words.next().expect("a command")).args(words).args(["-n", "-b", "-r", "out.raw", "deck.cir"]).current_dir(&folder).output();
    let raw = fs::read(folder.join("out.raw"));
    // Windows can hold the folder of a process for a moment after its end.
    let is_removed = (0..50).any(|attempt| {
        std::thread::sleep(Duration::from_millis(if attempt == 0 { 0 } else { 100 }));
        fs::remove_dir_all(&folder).is_ok()
    });
    assert!(is_removed, "{} is still there", folder.display());
    let output = run.expect("ngspice starts");
    let log = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && !log.to_lowercase().contains("error"), "{text}\n{log}");
    let mut sets = read_ngspice_raw(&raw.expect("a result")).expect("a result that can be read");
    for set in &mut sets {
        set.signals.retain(|signal| signal.quantity == Quantity::Voltage);
        set.signals.sort_by(|a, b| a.name.cmp(&b.name));
        assert!(!set.signals.is_empty(), "{log}");
    }
    sets
}

fn numbers(values: &Values) -> Vec<f64> {
    match values {
        Values::Real(values) => values.clone(),
        Values::Complex(values) => values.iter().flat_map(|value| [value.re, value.im]).collect(),
    }
}

/// The testbench with `top` flattened, and the rest as [`resolve_parameters`] gives it.
fn flattened(netlist: &Netlist) -> Result<Netlist> {
    Ok(Netlist { subcircuits: vec![flatten(netlist, "top")?], ..resolve_parameters(netlist)? })
}

#[test]
#[ignore = "needs an installed ngspice"]
fn a_written_testbench_means_the_same_to_ngspice() -> Result<()> {
    for (name, text) in TESTBENCHES {
        let text = format!("{name}\n{text}\n.end\n");
        let netlist = parse(&text, Dialect::Ngspice)?;
        let expected = simulate(&text);
        assert_eq!(expected.len(), 1, "{name}");
        for (form, netlist) in [("read", netlist.clone()), ("resolved", resolve_parameters(&netlist)?), ("flattened", flattened(&netlist)?)] {
            let written = write(&netlist, Dialect::Ngspice)?;
            let found = simulate(&written);
            assert_eq!(found.len(), 1, "{name}, {form}");
            let (found, expected) = (&found[0], &expected[0]);
            let sweep = |set: &WaveformSet| set.sweep.as_ref().map(|sweep| sweep.values.clone()).unwrap_or_default();
            let names = |set: &WaveformSet| set.signals.iter().map(|signal| signal.name.clone()).collect::<Vec<_>>();
            assert_eq!(names(found), names(expected), "{name}, {form}");
            assert_eq!(sweep(found).len(), sweep(expected).len(), "{name}, {form}");
            let mut largest = 0.0_f64;
            let pairs =
                found.signals.iter().zip(&expected.signals).map(|(found, expected)| (&found.name, numbers(&found.values), numbers(&expected.values)));
            for (signal, found, expected) in pairs.chain([(&"the sweep".to_owned(), sweep(found), sweep(expected))]) {
                for (found, expected) in found.iter().zip(&expected) {
                    largest = largest.max((found - expected).abs());
                    assert!(
                        (found - expected).abs() <= 1e-6 * expected.abs() + 1e-9,
                        "{name}, {form}, {signal}: {found} is not {expected}\n{written}"
                    );
                }
            }
            println!("{name}, {form}: {} points, {} voltages, largest difference {largest:e}", sweep(found).len().max(1), names(found).len());
        }
    }
    Ok(())
}

/// The forms and defaults that the documentation of [`TimeFunction`](siliconcraft_netlist::TimeFunction) states, each
/// against its formula.
#[test]
#[ignore = "needs an installed ngspice"]
fn the_documented_time_functions_are_those_of_ngspice() -> Result<()> {
    let (step, stop) = (10e-9, 1e-6);
    type Formula = fn(f64) -> f64;
    let cases: [(&str, Formula); 8] = [
        // TSTEP and TSTOP are 10 ns and 1 us.
        ("PULSE(1 2)", |t| 1.0 + (t / 10e-9).min(1.0)),
        ("PULSE(1 2 0.1u 0 0 0.2u 0)", |t| {
            if t < 0.1e-6 {
                1.0
            } else if t < 0.2e-6 {
                1.0 + ((t - 0.1e-6) / 10e-9).min(1.0)
            } else {
                2.0 - ((t - 0.31e-6) / 10e-9).clamp(0.0, 1.0)
            }
        }),
        ("SIN(1 2)", |t| 1.0 + 2.0 * (std::f64::consts::TAU * t / 1e-6).sin()),
        ("SIN(1 2 3meg 0.1u 2meg 30)", |t| {
            let t = (t - 0.1e-6).max(0.0);
            1.0 + 2.0 * (-t * 2e6).exp() * (std::f64::consts::TAU * 3e6 * t + 30_f64.to_radians()).sin()
        }),
        ("EXP(1 2 0.1u)", |t| {
            let rise = |t: f64, from: f64| if t > from { 1.0 - (-(t - from) / 10e-9).exp() } else { 0.0 };
            1.0 + rise(t, 0.1e-6) - rise(t, 0.11e-6)
        }),
        ("EXP(1 2 0.1u 50n 0.5u 80n)", |t| {
            let rise = |t: f64, from: f64, constant: f64| if t > from { 1.0 - (-(t - from) / constant).exp() } else { 0.0 };
            1.0 + rise(t, 0.1e-6, 50e-9) - rise(t, 0.5e-6, 80e-9)
        }),
        ("PWL(0.2u 1 0.6u 3)", |t| 1.0 + 2.0 * ((t - 0.2e-6) / 0.4e-6).clamp(0.0, 1.0)),
        ("PWL(0 0 0.1u 1 0.3u 3) r=0.1u td=50n", |t| {
            let t = t - 50e-9;
            if t < 0.1e-6 { (t / 0.1e-6).max(0.0) } else { 1.0 + 2.0 * ((t - 0.1e-6) % 0.2e-6) / 0.2e-6 }
        }),
    ];
    let sources: String = cases.iter().enumerate().map(|(at, (source, _))| format!("V{at} n{at} 0 {source}\n")).collect();
    let text = format!("functions\n{sources}.tran {step:e} {stop:e} 0 1n\n.end\n");
    let sets = simulate(&write(&parse(&text, Dialect::Ngspice)?, Dialect::Ngspice)?);
    let times = &sets[0].sweep.as_ref().expect("a sweep").values;
    for (at, (source, formula)) in cases.iter().enumerate() {
        let signal = sets[0].signals.iter().find(|signal| signal.name == format!("v(n{at})")).expect(source);
        for (time, found) in times.iter().zip(numbers(&signal.values)) {
            let is_jump = source.contains("r=") && ((time - 150e-9) / 0.2e-6).fract().min(1.0 - ((time - 150e-9) / 0.2e-6).fract()) < 1e-2;
            assert!(is_jump || (found - formula(*time)).abs() < 1e-6, "{source} at {time:e}: {found} is not {}", formula(*time));
        }
        println!("{source}: {} points", times.len());
    }
    Ok(())
}
