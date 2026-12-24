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

use siliconcraft_netlist::{Dialect, Netlist, Result, Subcircuit, flatten, flatten_as_drawn, parse, resolve_parameters, write};
use siliconcraft_waveform::{Quantity, Values, WaveformSet, read_ngspice_raw};

/// Each testbench has a circuit `top` in the instance `X0`.
const TESTBENCHES: [(&str, &str); 9] = [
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
    (
        "names on instances, multipliers and MIL",
        "\
.param wn=7 ratio={5mil/1mil}
.subckt cell p q wn=1 wp=1 k=1
.param low=3
R1 p 0 {wn}
R2 q 0 {wp} m={2*k}
I1 0 p 1
I2 0 q 1 m={k}
.ends
.subckt one p n=1
R1 p 0 {n}
R2 p 0 5mil
I1 0 p 1 m=1
.ends
.subckt two p
X1 p one m=1
.ends
.subckt own p m=2
X1 p plain n={m}
.ends
.subckt plain p n=1
R1 p 0 {n} m=2
I1 0 p 1
.ends
.subckt top a wn=5 low=4
.param wn_outer={wn} low_outer=low
X1 a1 a2 cell wn={wn} wp={2*wn_outer} k=3
X2 b1 b2 cell wn='2*wn' wp={low_outer+ratio}
X3 c1 c2 cell wp=wn_outer wn=3
X4 d1 d2 cell wn=wn wp={wn} k={1+1}
X5 e one m=3
X6 f one n={wn}
X7 g two m=3
X8 h own
R1 a 0 {low*wn}
.ends
X0 a top
V1 a 0 1
.op",
    ),
    (
        "the ground by each of its names",
        "\
.global gnd
.subckt cell a gnd
R1 a n 1k
R2 n gnd 1k
R3 a 0 2k
I1 GND n 1m
.ends
.subckt low a
R1 a n 3k
R2 n Gnd 4k
.ends
.subckt top in out gnd
X1 in gnd cell
X2 out 0 cell
X3 in low
R1 in out 1k
R2 out GND 5k
.ends
X0 a b GND top
V1 a gnd 1
R1 b 0 10k
.save all v(gnd) v(b,GND)
.nodeset v(0)=0 v(b)=1
.op",
    ),
];

/// A circuit whose subcircuit `s` has a port that ngspice connects to the ground, with the voltages that 1 A gives: by ngspice,
/// and by the reading in which it is on the net of the instance.
const GROUND_PORTS: [(&str, f64, f64); 5] = [
    (".subckt s p gnd\nR1 p gnd 2\n.ends\n.subckt top p\nX1 p n s\nR1 n 0 3\n.ends", 2.0, 5.0),
    (".subckt s p GND\nR1 p gnd 2\n.ends\n.subckt top p\nX1 p n s\nR1 n gnd 3\n.ends", 2.0, 5.0),
    (".subckt s GND p\nR1 p Gnd 2\n.ends\n.subckt top p\nX1 n p s\nR1 n 0 3\n.ends", 2.0, 5.0),
    (".subckt s p gnd\nX1 p gnd t\n.ends\n.subckt t p gnd\nR1 p gnd 2\n.ends\n.subckt top p\nX1 p n s\nR1 n 0 3\n.ends", 2.0, 5.0),
    (".subckt s p vss\nX1 p vss t\n.ends\n.subckt t p gnd\nR1 p gnd 2\n.ends\n.subckt top p\nX1 p n s\nR1 n 0 3\n.ends", 2.0, 5.0),
];

/// Main circuits with a voltage `v(p)` for which the word `gnd` is read as `0`, or stands for another net or value. Those
/// that [`parse`] refuses have the reason.
const WORDS: [(&str, f64, Option<&str>); 13] = [
    ("I1 0 p 1\nR1 p gnd 2", 2.0, None),
    ("I1 GND p 1\nR1 p Gnd 2\n.global gnd", 2.0, None),
    ("I1 0 p 1\nR1 p gnd! 2\nR2 gnd! 0 3", 5.0, None),
    // A comment on the line of an instance is no part of it. The adapter for ngspice relies on this to find such a port.
    ("I1 0 p 1\nX1 p n s ; a note\nR1 n 0 3\n.subckt s p gnd ; the supply\nR1 p gnd 2\n.ends", 2.0, None),
    ("I1 0 p 1\nX1 p // two nets\n+ n $ and the cell\n+ s // w=1\nR1 n 0 3\n.subckt s p gnd\nR1 p gnd 2\n.ends", 2.0, None),
    ("I1 0 p 1\nR1 p x.gnd 2\nR2 x.gnd gnd.x 3\nR3 gnd.x 00 4\nR4 00 0 5", 14.0, None),
    ("I1 0 p 1\nX1 p n s\nR1 n 0 3\n.subckt s a 0\nR1 a 0 2\n.ends", 2.0, Some("has port 0, which is always ground")),
    ("I1 0 p 1\nX1 p n1 n2 s\nR1 n1 0 3\nR2 n2 0 3\n.subckt s a gnd GND\nR1 a gnd 2\n.ends", 2.0, Some("has port \"GND\" twice")),
    // The width is 10 um, the length 1 um and the sheet resistance 100 ohms, so 10 ohms by the model.
    ("I1 0 p 1\nR1 p 0 rmod w=10u l=1u\n.model rmod r rsh=100", 10.0, None),
    ("I1 0 p 1\nR1 p 0 gnd w=10u l=1u\n.model gnd r rsh=100", 1e-3, Some("the model \"gnd\"")),
    ("V1 p 0 {2*(three)}\n.param three=3", 6.0, None),
    ("V1 p 0 {2*(gnd)}\n.param gnd=3", 0.0, Some("the parameter \"gnd\"")),
    ("V1 p 0 {gnd}\n.param gnd=3", 3.0, Some("the parameter \"gnd\"")),
];

/// Values that are refused because ngspice reads them differently: the cards of `s`, those of `top` and of the main
/// circuit, a part of the reason with both readings, and the voltage that 1 A gives by the reading of ngspice.
const REFUSED: [(&str, &str, &str, f64); 19] = [
    (
        " x=1 wn=1\nR1 p 0 {x}",
        " wn=5\nX1 p s x={2*wn}\n.ends",
        "\"x\" of \"X1\" in subcircuit \"top\": \"{2*wn}\": subcircuit \"s\" has \"wn\" too",
        2.0,
    ),
    (" wn=1 x=1\nR1 p 0 {x}", " wn=5\nX1 p s x={2*wn}\n.ends", "the value is 10 or 2", 2.0),
    (" wn=1 x=1\nR1 p 0 {x}", " wn=5\nX1 p s x=wn\n.ends", "the value is 5 or 1", 1.0),
    (" wn=1 x=1\nR1 p 0 {x}", " wn=5\nX1 p s wn={2*wn} x={2*wn}\n.ends", "the value is 10 or 20", 20.0),
    (" x=1\n.param k=3\nR1 p 0 {x}", " k=4\nX1 p s x={2*k}\n.ends", "the value is 8 or 6", 6.0),
    (" kind=slow w=3\nR1 p 0 {kind}", "\nX1 p s kind=w\n.ends", "the value is \"w\" or 3", 3.0),
    (" x=1\nR1 p 0 {x}", " m=7\nX1 p s x={m} m=2\n.ends", "the value is 7 or 2", 1.0),
    (" kind=slow\nR1 p 0 {kind}", " w=4\nX1 p mid\n.ends\n.subckt mid p\nX2 p s kind=w\n.ends", "has a parameter of that name", 4.0),
    (" x=1\nR1 p 0 {x}", "\nX1 p s x=5mil\n.ends", "the value is 0.000127 or 0.005", 0.005),
    (" x=1\nR1 p 0 {1000*x}", "\nX1 p s x={5mil}\n.ends", "the value is 0.000127 or 0.005", 5.0),
    ("\n.param x=5mil\nR1 p 0 {x}", "\nX1 p s\n.ends", "the value is 0.000127 or 0.005", 0.005),
    ("\nR1 p 0 '5mils'", "\nX1 p s\n.ends", "the value is 0.000127 or 0.005", 0.005),
    ("\nR1 p 0 6 m=2", "\nX1 p s m=3\n.ends", "its m is 6 or 3", 2.0),
    ("\nR1 p 0 6 m=2", "\nX1 p s m=1\n.ends", "its m is 2 or 1", 6.0),
    ("\nR1 p 0 6 m=2", "\nX1 p s\nX2 q s m=5\n.ends", "its m is 2 or 1", 6.0),
    ("\nR1 p 0 6", "\nX1 p mid m=3\n.ends\n.subckt mid p\nX2 p s m=2\n.ends", "its m is 6 or 3", 2.0),
    (" m=2\nR1 p 0 {m}", "\nX1 p mid m=3\n.ends\n.subckt mid p\nX2 p s\n.ends", "ngspice 42 sets it to 3", 3.0),
    // The card of X2 is before that of X1, and the `m` of X1 is lost.
    (" k=1\nR1 p 0 {6*k}\n.ends\n.subckt mid p\nX2 p s", "\nX1 p mid m=3\n.ends", "its m is 3 or 1", 6.0),
    // Here the `m` of an instance beside X1 gets to X3 and from there to every instance of `s`.
    (" k=1\nR1 p 0 {6*k} m=2", "\nX1 p s\nX2 q mid m=5\n.ends\n.subckt mid p\nX3 p s\n.ends", "its m is 2 or 1", 6.0),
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
    if !output.status.success() || log.to_lowercase().contains("error") {
        panic!("{text}\n{log}");
    }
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

/// What is refused as read differently by ngspice is read differently, so no refusal is without a reason.
#[test]
#[ignore = "needs an installed ngspice"]
fn ngspice_reads_what_is_refused_differently() -> Result<()> {
    for (inner, outer, reason, expected) in REFUSED {
        let text = format!("refused\n.subckt s p{inner}\n.ends\n.subckt top p{outer}\nX0 p top\nI1 0 p 1\n.op\n.end\n");
        let refusal = flatten(&parse(&text, Dialect::Ngspice)?, "top").expect_err(&text).to_string();
        assert!(refusal.contains(reason), "{text}{refusal}");
        let sets = simulate(&text);
        let found = voltage(&sets, "v(p)");
        assert!((found - expected).abs() <= 1e-6 * expected, "{text}{found} is not {expected}: {refusal}");
        println!("{found}: {refusal}");
    }
    Ok(())
}

fn voltage(sets: &[WaveformSet], name: &str) -> f64 {
    let signal = sets[0].signals.iter().find(|signal| signal.name == name).expect(name);
    numbers(&signal.values)[0]
}

/// ngspice connects a port `gnd` to the ground, whatever its instance says. So such a circuit is not flattened for a
/// simulation, and what is flattened for a comparison with a layout is another circuit to ngspice.
#[test]
#[ignore = "needs an installed ngspice"]
fn ngspice_connects_a_port_named_gnd_to_the_ground() -> Result<()> {
    for (circuits, expected, drawn) in GROUND_PORTS {
        let text = format!("ports\n{circuits}\nX0 p top\nI1 0 p 1\n.op\n.end\n");
        let netlist = parse(&text, Dialect::Ngspice)?;
        let found = voltage(&simulate(&text), "v(p)");
        assert!((found - expected).abs() < 1e-6, "{text}{found} is not {expected}");
        let refusal = flatten(&netlist, "top").expect_err(&text).to_string();
        assert!(refusal.contains("ngspice 42 connects a port of that name to the ground and ignores the net"), "{refusal}");
        let as_drawn = Netlist { subcircuits: vec![flatten_as_drawn(&netlist, "top")?], ..netlist };
        let found = voltage(&simulate(&write(&as_drawn, Dialect::Ngspice)?), "v(p)");
        assert!((found - drawn).abs() < 1e-6, "{text}{found} is not {drawn}");
        println!("{expected} by ngspice, {drawn} as drawn: {refusal}");
    }
    Ok(())
}

#[test]
#[ignore = "needs an installed ngspice"]
fn ngspice_reads_the_word_gnd_as_documented() -> Result<()> {
    for (cards, expected, reason) in WORDS {
        let text = format!("words\n{cards}\n.op\n.end\n");
        let found = voltage(&simulate(&text), "v(p)");
        assert!((found - expected).abs() <= 1e-6 * expected.abs() + 1e-9, "{text}{found} is not {expected}");
        match reason {
            None => assert!((voltage(&simulate(&write(&parse(&text, Dialect::Ngspice)?, Dialect::Ngspice)?), "v(p)") - expected).abs() < 1e-6),
            Some(reason) => {
                let refusal = parse(&text, Dialect::Ngspice).expect_err(&text).to_string();
                assert!(refusal.contains(reason), "{refusal}");
            }
        }
        println!("{found}: {}", cards.replace('\n', " / "));
    }
    Ok(())
}

/// Numbers that look random and are the same in every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % limit
    }

    /// A positive number, or an expression that has positive values, with some of these names.
    fn value(&mut self, names: &[&str]) -> String {
        let name = |random: &mut Self| names[random.below(names.len())].to_owned();
        match self.below(6) {
            0 => (1 + self.below(4)).to_string(),
            1 | 2 => format!("{{{}}}", name(self)),
            3 => format!("{{{}*{}}}", 1 + self.below(3), name(self)),
            _ => format!("'{} + {}*{}'", name(self), 1 + self.below(3), name(self)),
        }
    }

    /// Up to four subcircuits below each other that use the same names, in different orders. ngspice can treat an `m`
    /// differently if the subcircuits themselves are in another order, so they are in any.
    fn hierarchy(&mut self) -> String {
        const LEVELS: usize = 4;
        let has_multipliers = self.below(2) == 0;
        let mut circuits = Vec::new();
        for level in 0..LEVELS {
            let mut text = String::new();
            let (a, b) = (format!("a={}", self.value(&["g"])), format!("b={}", self.value(&["a", "g"])));
            let parameters = if self.below(2) == 0 { format!("{a} {b}") } else { format!("{b} {a}") };
            let name = if level == 0 { "top".to_owned() } else { format!("s{level}") };
            text += &format!(".subckt {name} p {parameters}\n");
            let local = format!(".param c={}\n", self.value(&["a", "b", "g"]));
            let is_first = self.below(2) == 0;
            text += if is_first { &local } else { "" };
            let multiplier = |random: &mut Self| if random.below(4) == 0 { format!(" m={}", 1 + random.below(3)) } else { String::new() };
            text += &format!("I1 0 n 1\nR1 n 0 {}{}\n", self.value(&["a", "b", "c", "g"]), multiplier(self));
            text += &format!("I2 0 p {}{}\n", self.value(&["a", "b", "c", "g"]), multiplier(self));
            for instance in 0..if level + 1 < LEVELS { 1 + self.below(2) } else { 0 } {
                text += &format!("X{instance} p s{}", level + 1 + self.below(LEVELS - level - 1));
                // Mostly the names that are certain, so that enough of the hierarchies are accepted.
                for (name, certain) in [("b", ["b", "g"]), ("a", ["a", "g"])] {
                    if self.below(2) == 0 {
                        let value = if self.below(4) == 0 { self.value(&["a", "b", "c", "g"]) } else { self.value(&certain) };
                        text += &format!(" {name}={value}");
                    }
                }
                text += &if has_multipliers && self.below(2) == 0 { format!(" m={}", 1 + self.below(3)) } else { String::new() };
                text += "\n";
            }
            text += if is_first { "" } else { &local };
            text += ".ends\n";
            circuits.insert(self.below(circuits.len() + 1), text);
        }
        circuits.concat()
    }
}

/// Every hierarchy that is accepted gives the same voltages when it is flattened, whatever order ngspice looks its
/// names up in.
#[test]
#[ignore = "needs an installed ngspice"]
fn random_hierarchies_mean_the_same_to_ngspice() -> Result<()> {
    let mut random = Random(0x5EED_CAFE);
    let (mut compared, mut refused) = (0, 0);
    while compared < 60 {
        let text = format!("random\n.param g={}\n{}X0 p top\nR0 p 0 1\n.op\n.end\n", 1 + random.below(3), random.hierarchy());
        let netlist = parse(&text, Dialect::Ngspice)?;
        let Ok(flat) = flattened(&netlist) else {
            refused += 1;
            continue;
        };
        let expected = simulate(&text);
        let written = write(&flat, Dialect::Ngspice)?;
        let voltages =
            |sets: &[WaveformSet]| -> Vec<_> { sets[0].signals.iter().map(|signal| (signal.name.clone(), numbers(&signal.values)[0])).collect() };
        let (found, expected) = (voltages(&simulate(&written)), voltages(&expected));
        let is_equal =
            |((name, found), (other, expected)): (&(String, f64), &(String, f64))| name == other && (found - expected).abs() <= 1e-6 * expected.abs();
        assert!(found.len() == expected.len() && found.iter().zip(&expected).all(is_equal), "{text}\n{written}\n{found:?}\n{expected:?}");
        compared += 1;
    }
    println!("{compared} are equal, and {refused} are refused");
    Ok(())
}

/// The ground has a random name in each place of a random hierarchy, and some ports have its name.
#[test]
#[ignore = "needs an installed ngspice"]
fn random_names_of_the_ground_mean_the_same_to_ngspice() -> Result<()> {
    const LEVELS: usize = 4;
    let mut random = Random(0x6A09_E667);
    let (mut compared, mut refused) = (0, 0);
    while compared < 60 {
        let ground = |random: &mut Random| ["0", "gnd", "GND"][random.below(3)];
        let mut text = String::from("random ground\n");
        for level in 0..LEVELS {
            let port = ["q", "gnd", "GND"][random.below(3)];
            let name = if level == 0 { "top".to_owned() } else { format!("s{level}") };
            text +=
                &format!(".subckt {name} p {port}\nI1 {} n 1\nR1 n {} 2\nR2 p {} 3\n", ground(&mut random), ground(&mut random), ground(&mut random));
            text += &format!("R3 p n {}\nR4 {port} n 7\n", 4 + random.below(3));
            for instance in 0..if level + 1 < LEVELS { 1 + random.below(2) } else { 0 } {
                let first = ["p", "n", "k", port][random.below(4)];
                let second = match random.below(5) {
                    0 => "p",
                    1 => port,
                    _ => ground(&mut random),
                };
                text += &format!("X{instance} {first} {second} s{}\n", level + 1 + random.below(LEVELS - level - 1));
            }
            text += ".ends\n";
        }
        text += &format!("X0 a b top\nV1 a {} 1\nR0 b {} 5\n.op\n.end\n", ground(&mut random), ground(&mut random));
        let netlist = parse(&text, Dialect::Ngspice)?;
        // The main circuit too, because it can have a port `gnd` of the top on the net `b`.
        let main =
            Subcircuit { name: "main".into(), devices: netlist.devices.clone(), instances: netlist.instances.clone(), ..Subcircuit::default() };
        let whole = Netlist { subcircuits: [netlist.subcircuits.clone(), vec![main]].concat(), ..Netlist::default() };
        let flat = match flatten(&whole, "main") {
            Ok(flat) => flat,
            Err(refusal) => {
                assert!(refusal.to_string().contains("ignores the net"), "{refusal}");
                refused += 1;
                continue;
            }
        };
        let flat = Netlist { devices: flat.devices, directives: netlist.directives.clone(), ..Netlist::default() };
        let voltages =
            |sets: &[WaveformSet]| -> Vec<_> { sets[0].signals.iter().map(|signal| (signal.name.clone(), numbers(&signal.values)[0])).collect() };
        let written = write(&flat, Dialect::Ngspice)?;
        let (found, expected) = (voltages(&simulate(&written)), voltages(&simulate(&text)));
        let is_equal = |((name, found), (other, expected)): (&(String, f64), &(String, f64))| {
            name == other && (found - expected).abs() <= 1e-6 * expected.abs() + 1e-9
        };
        assert!(found.len() == expected.len() && found.iter().zip(&expected).all(is_equal), "{text}\n{written}\n{found:?}\n{expected:?}");
        compared += 1;
    }
    println!("{compared} are equal, and {refused} are refused");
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
