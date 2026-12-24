use std::f64::consts::{PI, TAU};

use proptest::prelude::*;

use super::*;
use crate::{Complex, Edge, Measurement, Quantity, Sweep, measure, write_csv};

fn signal(name: &str, quantity: Quantity, values: Values) -> Signal {
    Signal { name: name.into(), quantity, attributes: Vec::new(), values }
}

fn sweep(name: &str, quantity: Quantity, values: &[f64]) -> Option<Sweep> {
    Some(Sweep { name: name.into(), quantity, attributes: Vec::new(), values: values.to_vec() })
}

/// A transient of two voltages, a current and a signal without a known unit.
fn transient() -> WaveformSet {
    let real = |name: &str, quantity, values: &[f64]| signal(name, quantity, Values::Real(values.to_vec()));
    WaveformSet {
        sweep: sweep("time", Quantity::Time, &[0.0, 1.0, 3.0]),
        signals: vec![
            real("v(a)", Quantity::Voltage, &[1.0, 2.0, 4.0]),
            real("v(b)", Quantity::Voltage, &[-2.0, 0.5, 8.0]),
            real("i(v1)", Quantity::Current, &[0.5, 0.25, -2.0]),
            real("x", Quantity::Other("notype".into()), &[3.0, 3.0, 9.0]),
            real("@m1[gm]", Quantity::Other("admittance".into()), &[1.0, 2.0, 3.0]),
            real("@c1[cap]", Quantity::Other("capacitance".into()), &[1.0, 1.0, 1.0]),
            real("v(net-1)", Quantity::Voltage, &[7.0, 7.0, 7.0]),
        ],
        ..WaveformSet::default()
    }
}

/// A result over frequencies, with one complex voltage for each name and a current.
fn response(frequencies: &[f64], signals: &[(&str, &[Complex])]) -> WaveformSet {
    let signals = signals.iter().map(|(name, values)| {
        let quantity = if name.starts_with('i') { Quantity::Current } else { Quantity::Voltage };
        signal(name, quantity, Values::Complex(values.to_vec()))
    });
    WaveformSet { sweep: sweep("frequency", Quantity::Frequency, frequencies), signals: signals.collect(), ..WaveformSet::default() }
}

fn z(re: f64, im: f64) -> Complex {
    Complex { re, im }
}

fn reals(set: &WaveformSet, text: &str) -> Vec<f64> {
    match derive(set, text) {
        Ok(Signal { values: Values::Real(values), .. }) => values,
        other => panic!("{text}: {other:?}"),
    }
}

fn complexes(set: &WaveformSet, text: &str) -> Vec<Complex> {
    match derive(set, text) {
        Ok(Signal { values: Values::Complex(values), .. }) => values,
        other => panic!("{text}: {other:?}"),
    }
}

fn reason(set: &WaveformSet, text: &str) -> String {
    match derive(set, text) {
        Err(Refusal::Invalid { what: WHAT, reason } | Refusal::Unsupported { what: WHAT, reason }) => reason,
        other => panic!("{text}: {other:?}"),
    }
}

fn near(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0)
}

#[test]
fn real_signals_are_calculated_sample_by_sample() {
    let set = transient();
    for (text, expected) in [
        ("v(a)", [1.0, 2.0, 4.0]),
        ("v(a)-v(b)", [3.0, 1.5, -4.0]),
        ("v(a)/v(b)", [-0.5, 4.0, 0.5]),
        ("v(a)-0.5", [0.5, 1.5, 3.5]),
        ("1-v(a)/2*4", [-1.0, -3.0, -7.0]),
        ("-v(a)*i(v1)", [-0.5, -0.5, 8.0]),
        ("v(a)^2", [1.0, 4.0, 16.0]),
        ("v(b)^3", [-8.0, 0.125, 512.0]),
        ("2^-v(a)", [0.5, 0.25, 0.0625]),
        ("time*2k", [0.0, 2000.0, 6000.0]),
        ("abs(v(b))", [2.0, 0.5, 8.0]),
        ("min(v(a),v(b))", [-2.0, 0.5, 4.0]),
        ("max(v(a),1.5)", [1.5, 2.0, 4.0]),
        ("sqrt(v(a)^2)", [1.0, 2.0, 4.0]),
        ("log10(100*v(a)/v(a))", [2.0, 2.0, 2.0]),
        ("ln(exp(x/3))", [1.0, 1.0, 3.0]),
        ("db20(v(b)/v(b)/10)", [-20.0, -20.0, -20.0]),
        ("db10(v(a)/v(a)*1k)", [30.0, 30.0, 30.0]),
        ("'v(net-1)'-v(a)", [6.0, 5.0, 3.0]),
        ("0.9", [0.9, 0.9, 0.9]),
        ("(v(a)-1)^0", [1.0, 1.0, 1.0]),
        // Slopes of 1 and 1, and of 2.5 and 3.75: the longer step weighs less.
        ("deriv(v(a))", [1.0, 1.0, 1.0]),
        ("deriv(v(b))", [2.5, 2.5 + 1.25 / 3.0, 3.75]),
        ("integ(v(a))", [0.0, 1.5, 7.5]),
        ("integ(deriv(v(a)))+1", [1.0, 2.0, 4.0]),
    ] {
        let values = reals(&set, text);
        assert!(values.iter().zip(expected).all(|(value, expected)| near(*value, expected)), "{text}: {values:?}");
    }
    let named = derive(&set, " v(a) - v(b) ").unwrap();
    assert_eq!((named.name.as_str(), named.quantity, named.attributes.len()), ("v(a) - v(b)", Quantity::Voltage, 0));
}

#[test]
fn complex_signals_are_calculated_with_both_parts() {
    let set =
        response(&[1.0, 10.0], &[("v(out)", &[z(0.0, 2.0), z(-1.0, -1.0)]), ("v(in)", &[z(1.0, 1.0), z(2.0, 0.0)]), ("i(v1)", &[z(3.0, 4.0); 2])]);
    assert_eq!(complexes(&set, "v(out)/v(in)"), [z(1.0, 1.0), z(-0.5, -0.5)]);
    assert_eq!(complexes(&set, "v(out)*v(in)"), [z(-2.0, 2.0), z(-2.0, -2.0)]);
    assert_eq!(complexes(&set, "1-v(out)"), [z(1.0, -2.0), z(2.0, 1.0)]);
    assert_eq!(complexes(&set, "-v(out)*2"), [z(0.0, -4.0), z(2.0, 2.0)]);
    assert_eq!(complexes(&set, "v(out)/frequency"), [z(0.0, 2.0), z(-0.1, -0.1)]);
    assert_eq!(complexes(&set, "deriv(v(out))"), [z(-1.0 / 9.0, -3.0 / 9.0); 2]);
    assert_eq!(complexes(&set, "integ(v(out))"), [z(0.0, 0.0), z(-4.5, 4.5)]);
    for (text, expected) in [
        ("abs(i(v1))", [5.0, 5.0]),
        ("re(v(out))", [0.0, -1.0]),
        ("im(v(out))", [2.0, -1.0]),
        ("phase_deg(v(out))", [90.0, -135.0]),
        ("unwrapped_phase_deg(v(out))", [90.0, 225.0]),
        ("phase_deg(-v(in))", [-135.0, 180.0]),
        ("db20(v(in)*v(in)/v(in)/v(in)*10)", [20.0, 20.0]),
        ("re(v(in))*re(i(v1)) + im(v(in))*im(i(v1))", [7.0, 6.0]),
    ] {
        let values = reals(&set, text);
        assert!(values.iter().zip(expected).all(|(value, expected)| near(*value, expected)), "{text}: {values:?}");
    }
    // The negative real axis has one phase, whatever the sign of the zero.
    let axis = response(&[1.0, 2.0, 3.0], &[("v(a)", &[z(-1.0, 0.0), z(-1.0, -0.0), z(-1.0, -1e-20)])]);
    assert_eq!(reals(&axis, "phase_deg(v(a))"), [180.0; 3], "-180 is not in the range, for a number just below the axis too");
    assert_eq!(reals(&axis, "unwrapped_phase_deg(v(a))"), [180.0; 3]);
}

/// The unit of a result, or `?` if it is not known.
fn unit(set: &WaveformSet, text: &str) -> String {
    let quantity = derive(set, text).unwrap_or_else(|refusal| panic!("{text}: {refusal}")).quantity;
    match quantity {
        Quantity::Untracked => "untracked".to_owned(),
        _ if quantity.is_unknown() => "?".to_owned(),
        _ => quantity.unit().unwrap_or_default(),
    }
}

#[test]
fn a_result_has_a_unit_only_if_the_expression_settles_it() {
    let set = transient();
    for (text, expected) in [
        ("v(a)-v(b)", "V"),
        ("v(a)-0.5", "V"),
        ("0.5-v(a)", "V"),
        ("-v(a)", "V"),
        ("max(v(a), 0)", "V"),
        ("abs(v(a))", "V"),
        ("v(a)/v(b)", ""),
        ("1-v(a)/v(b)", ""),
        ("v(a)*i(v1)", "W"),
        ("v(a)/i(v1)", "ohm"),
        ("i(v1)/v(a)", "S"),
        ("v(a)*@m1[gm]", "A"),
        ("@m1[gm]/i(v1)", "1/V"),
        ("v(a)^2", "V^2"),
        ("v(a)^-1", "1/V"),
        ("sqrt(v(a)^2+v(b)^2)", "V"),
        ("deriv(v(a))", "V/s"),
        ("integ(i(v1))", "C"),
        ("integ(v(a)*i(v1))", "J"),
        ("i(v1)/deriv(v(b))", "F"),
        ("db20(v(a)/v(a))", "dB"),
        ("db20(v(a))-db20(v(b))", "dB"),
        ("3-db20(v(a))", "dB"),
        ("time", "s"),
        // A number may be a factor, a voltage or a resistance.
        ("i(v1)*1.8", "?"),
        ("v(a)/50", "?"),
        ("(v(a)+v(b))/2", "?"),
        ("1/v(a)", "?"),
        ("0.9", "?"),
        ("x", "?"),
        ("x*v(a)", "?"),
        ("2^(v(a)/v(b))", "?"),
        ("0.7+0.4*sqrt(v(a)+0.6)", "?"),
        ("v(a)^0.5", "untracked"),
        ("(v(a)^2)^0.5", "V"),
        ("v(a)^x", "untracked"),
        ("sqrt(v(a))-sqrt(v(a)+0.6)", "untracked"),
        ("deriv(db20(v(a)))", "untracked"),
        // The logarithm of a number is a number.
        ("exp(v(a))", ""),
        ("ln(v(a)/v(a))", ""),
        ("deriv(ln(v(a)))", "1/s"),
        // The sum of two is in the unit that one of them has.
        ("v(a)+50*i(v1)", "V"),
        ("v(a)+0.4*sqrt(v(a))", "V"),
        ("v(a)+x", "V"),
    ] {
        assert_eq!(unit(&set, text), expected, "{text}");
    }
    let set = response(&[1.0, 10.0], &[("v(out)", &[z(1.0, 1.0); 2]), ("i(v1)", &[z(1.0, 0.0); 2])]);
    for (text, expected) in [
        ("v(out)/v(out)", ""),
        ("v(out)/i(v1)", "ohm"),
        ("phase_deg(v(out))+180", "deg"),
        ("unwrapped_phase_deg(v(out))", "deg"),
        ("abs(v(out))*abs(i(v1))", "W"),
        ("im(i(v1)/v(out))/frequency", "A/(V Hz)"),
        ("frequency", "Hz"),
    ] {
        assert_eq!(unit(&set, text), expected, "{text}");
    }
}

#[test]
fn sums_and_decibels_of_the_wrong_units_are_refused() {
    let mut set = transient();
    set.signals.push(signal("@r1[p]", Quantity::Other("power".into()), Values::Real(vec![1.0; 3])));
    for (text, expected) in [
        ("v(a)+i(v1)", "at character 5 of the expression, \"+i(v1)\": this puts V and A together. Multiply one of them"),
        ("v(a)-v(a)/v(b)", "this puts V and ratio together"),
        ("v(a)+@m1[gm]", "this puts V and S together"),
        ("v(a)-@c1[cap]", "this puts V and capacitance together"),
        ("min(v(a), i(v1))", "this puts V and A together"),
        ("db20(v(a))+v(a)", "this puts dB and V together"),
        ("v(a)+sqrt(v(a))", "this puts V and a unit without a name together"),
        ("v(a)-exp(-time/time)", "this puts V and ratio together"),
        ("time-deriv(v(a))", "this puts s and V/s together"),
        ("db10(v(a))", "db10 of a value in V, for which decibels are db20"),
        ("db20(v(a)*i(v1))", "db20 of a value in W, for which decibels are db10"),
        ("db20(db20(v(a)))", "db20 of a value in dB"),
        // What ngspice calls a power is one.
        ("db20(@r1[p])", "db20 of a value in W, for which decibels are db10"),
        ("phase_deg(v(a))", "phase_deg needs complex values, as those of an AC analysis, and these are real"),
        ("im(v(a))", "im needs complex values"),
    ] {
        assert!(reason(&set, text).contains(expected), "{text}: {}", reason(&set, text));
    }
    let set = response(&[1.0, 10.0], &[("v(out)", &[z(1.0, 1.0); 2]), ("i(v1)", &[z(1.0, 0.0); 2])]);
    for (text, expected) in [
        ("v(out)*i(v1)", "the product of a complex voltage and a complex current is not their power. For v and i that is re(v)*re(i) + im(v)*im(i)"),
        ("v(out)^2", "a power needs real numbers. Write abs(x)^2 for the square of a magnitude, and x*x"),
        ("2^v(out)", "a power needs real numbers"),
        ("sqrt(v(out))", "sqrt needs real values, and these are complex. Take their abs, re or im first"),
        ("max(1, v(out))", "max needs real values"),
        ("db10(v(out))", "db10 needs real values"),
        ("re(abs(v(out)))", "re needs complex values"),
        ("db20(unwrapped_phase_deg(v(out)))", "db20 of a value in deg"),
        ("db10(unwrapped_phase_deg(v(out))-180)", "db10 of a value in deg"),
    ] {
        assert!(reason(&set, text).contains(expected), "{text}: {}", reason(&set, text));
    }
}

/// Half of `v*i` is the first thing to write for the power of two amplitudes, and it is as wrong as `v*i`.
#[test]
fn a_factor_does_not_hide_the_product_of_a_complex_voltage_and_current() {
    let set = response(&[1.0, 10.0], &[("v(out)", &[z(1.0, 1.0); 2]), ("v(in)", &[z(2.0, 0.0); 2]), ("i(v1)", &[z(0.0, 1.0); 2])]);
    for text in [
        "0.5*v(out)*i(v1)",
        "re(-v(out)/2*i(v1))",
        "v(out)/sqrt(2)*(i(v1)/sqrt(2))",
        "(1+1)*v(out)*i(v1)",
        "max(1,2)^2*i(v1)*v(out)",
        "(2*v(out)-1)*i(v1)",
        "(v(out)/2+v(in)/2)*i(v1)",
        "integ(2*v(out))*deriv(i(v1))",
        "v(out)/(1/i(v1))",
        "v(out)*v(out)/(v(out)/i(v1))",
    ] {
        assert!(reason(&set, text).contains("the product of a complex voltage and a complex current is not their power"), "{text}");
    }
    // In the steps that a designer takes: the effective values first, and then their product.
    for texts in [
        &["vp = v(out)/sqrt(2)", "ip = i(v1)/sqrt(2)", "p = vp*ip"][..],
        &["half = v(out)/2", "same = half-0", "p = re(same*i(v1))"],
        &["y = i(v1)/(2*v(out))", "p = 0.5*v(out)*v(out)*y"],
    ] {
        let list = derivations(texts);
        let answers = add_derived(&mut set.clone(), &list);
        let (last, others) = answers.split_last().unwrap();
        assert!(others.iter().all(Result::is_ok), "{texts:?}");
        assert!(
            last.as_ref().unwrap_err().to_string().contains("the product of a complex voltage and a complex current is not their power"),
            "{texts:?}"
        );
        let before = check_for_analysis(&list, Some(("frequency", Quantity::Frequency)), true);
        assert!(before.unwrap_err().to_string().contains("\"p\" cannot come from this analysis"), "{texts:?}");
    }
    let gain = derivations(&["twice = 2*v(out)", "gain = twice/v(in)", "drop = twice*(i(v1)/i(v1))", "current = i(v1)*gain"]);
    assert!(add_derived(&mut set.clone(), &gain).iter().all(Result::is_ok));
    // The power as the refusal writes it, products that are none, and a power times a gain.
    assert_eq!(reals(&set, "(re(v(out))*re(i(v1)) + im(v(out))*im(i(v1)))/2"), [0.5; 2]);
    assert_eq!(complexes(&set, "0.5*v(out)*v(in)"), [z(1.0, 1.0); 2]);
    assert_eq!(complexes(&set, "50*i(v1)+v(out)"), [z(1.0, 51.0); 2]);
    assert_eq!(complexes(&set, "50*i(v1)*(v(out)/v(in))"), [z(-25.0, 25.0); 2]);
    assert_eq!(complexes(&set, "re(v(in))*i(v1)*(v(out)/v(in))"), [z(-1.0, 1.0); 2]);
}

/// The jump of a phase must not turn into a slope, a product or a crossing.
#[test]
fn a_wrapped_phase_is_not_taken_for_a_line() {
    // -170, 170 and 150 degrees: it falls by 20 degrees each time.
    let at = |degrees: f64| z(f64::to_radians(degrees).cos(), f64::to_radians(degrees).sin());
    let values = [at(-170.0), at(170.0), at(150.0)];
    let mut set = response(&[1.0, 2.0, 3.0], &[("v(out)", &values)]);
    for text in [
        "2*phase_deg(v(out))",
        "phase_deg(v(out))/360",
        "phase_deg(v(out))^2",
        "deriv(phase_deg(v(out))+180)",
        "integ(-phase_deg(v(out)))",
        "exp(phase_deg(v(out)))",
        // These would leave a jump of less than 180 degrees, which looks like a line.
        "min(phase_deg(v(out)), 0)",
        "max(0, phase_deg(v(out)))",
        "abs(phase_deg(v(out))-20)",
    ] {
        assert!(reason(&set, text).contains("phase_deg jumps by 360 where it passes 180"), "{text}");
    }
    let slopes = reals(&set, "deriv(unwrapped_phase_deg(v(out)))");
    assert!(slopes.iter().all(|slope| near(*slope, -20.0)), "{slopes:?}");

    let derivations =
        ["ph = phase_deg(v(out))", "margin = 180 + ph", "smooth = unwrapped_phase_deg(v(out))"].map(|text| Derivation::parse(text).unwrap());
    assert!(add_derived(&mut set, &derivations).iter().all(Result::is_ok));
    let crossing = |signal: &str, level, edge| {
        let crossing = crate::Crossing { signal: signal.into(), level, edge };
        measure(&set, &Measurement::Crossing { crossing, after: None })
    };
    let refused = |answer: Result<f64>| answer.expect_err("there is no line").to_string();
    assert!(refused(crossing("ph", 0.0, Edge::Rising)).contains("jumps by 340"));
    assert!(refused(crossing("margin", 200.0, Edge::Rising)).contains("where it passes 180. Derive it with unwrapped_phase_deg"));
    assert!(near(crossing("ph", 160.0, Edge::Falling).unwrap(), 2.5), "the phase does not jump there");
    // It passes both of these between the first two samples, whose values are nearer to zero.
    for level in [-175.0, 175.0] {
        assert!(refused(crossing("ph", level, Edge::Falling)).contains("jumps by 340"), "{level}");
    }
    let after = crate::Crossing { signal: "ph".into(), level: 175.0, edge: Edge::Falling };
    let none = measure(&set, &Measurement::Crossing { crossing: after, after: Some(2.5) });
    assert!(refused(none).contains("does not fall through 175"), "the jump is before that");
    let itself = crate::compare(&set, &set, crate::Tolerance { absolute: 0.0, relative: 0.0 });
    assert!(itself.unwrap_err().to_string().contains("the phase \"ph\" jumps by 360 degrees"));
    assert!(near(crossing("smooth", -180.0, Edge::Falling).unwrap(), 1.5));
    let value_at = |at| measure(&set, &Measurement::ValueAt { signal: "ph".into(), at });
    assert!(near(value_at(2.0).unwrap(), 170.0) && near(value_at(2.5).unwrap(), 160.0));
    assert!(refused(value_at(1.5)).contains("between 1 and 2"));
    assert!(refused(measure(&set, &Measurement::Average { signal: "ph".into() })).contains("jumps by"));
    assert!(near(measure(&set, &Measurement::Average { signal: "smooth".into() }).unwrap(), -190.0));
    assert!(near(measure(&set, &Measurement::Max { signal: "ph".into() }).unwrap(), 170.0));
}

#[test]
fn what_has_no_finite_value_is_refused_with_its_place() {
    let mut set = transient();
    set.signals[1].values = Values::Real(vec![-2.0, 0.0, 1e300]);
    for (text, expected) in [
        ("v(a)/v(b)", "at character 5 of the expression, \"/v(b)\": 2.0 / 0.0 is not a finite number at point 1, where \"time\" is 1.0 s"),
        ("v(b)/v(b)", "0.0 / 0.0 is not a finite number at point 1"),
        ("1+sqrt(v(b))", "at character 3 of the expression, \"sqrt(v(b))\": sqrt(-2.0) is not a finite number at point 0"),
        ("ln(v(a)-1)", "ln(0.0) is not"),
        ("db20(v(b)/v(a))", "db20(0.0) is not a finite number at point 1"),
        ("db10(0-v(a)/v(a))", "db10(-1.0) is not a finite number at point 0"),
        ("v(b)^0.5", "-2.0 ^ 0.5 is not"),
        ("(v(a)-1)^-1", "0.0 ^ -1.0 is not"),
        ("v(b)*v(b)", "1e300 * 1e300 is not a finite number at point 2, where \"time\" is 3.0 s"),
        ("exp(v(b))", "exp(1e300) is not"),
    ] {
        let reason = derive(&set, text).expect_err(text).to_string();
        assert!(reason.contains(expected), "{text}: {reason}");
    }
    set.sweep = sweep("time", Quantity::Time, &[0.0, 1.0, 9.0]);
    assert!(reason(&set, "integ(v(b)*1.7e8)").contains("integ is not a finite number at point 2, where \"time\" is 9.0 s"));
    set.sweep = sweep("time", Quantity::Time, &[0.0, 1e-300, 9.0]);
    assert!(reason(&set, "deriv(v(a)*1e10)").contains("deriv is not a finite number at point 0"));
    let set = response(&[1.0, 2.0], &[("v(a)", &[z(1.0, 0.0), z(0.0, -0.0)]), ("v(b)", &[z(1.0, 1.0); 2])]);
    assert!(reason(&set, "phase_deg(v(a))").contains("phase_deg(0.0) is not a finite number at point 1, where \"frequency\" is 2.0 Hz"));
    assert!(
        reason(&set, "unwrapped_phase_deg(v(a))").contains(": unwrapped_phase_deg(0.0) is not a finite number at point 1"),
        "the name that was written"
    );
    assert!(reason(&set, "v(b)/v(a)").contains("(1.0+1.0j) / (0.0-0.0j) is not a finite number"));
    let set = response(&[1.0, 10.0], &[("v(a)", &[z(0.0, 1e308); 2])]);
    assert!(reason(&set, "integ(v(a))").contains("integ is not a finite number at point 1, where \"frequency\" is 10.0 Hz"));

    // The same for what a simulator wrote, as in the other operations.
    let mut broken = transient();
    broken.signals[0].values = Values::Real(vec![1.0, f64::NAN, 1.0]);
    assert!(reason(&broken, "2*v(a)").contains("signal \"v(a)\" is NaN at point 1"));
    assert!(derive(&broken, "2*v(b)").is_ok(), "it is not used");
    broken.sweep = sweep("time", Quantity::Time, &[0.0, f64::INFINITY, 1.0]);
    for text in ["time", "2*v(b)", "1"] {
        assert!(reason(&broken, text).contains("the sweep is inf at point 1"), "{text}: a sample without a place");
    }
}

#[test]
fn a_result_that_does_not_fit_is_refused() {
    let mut set = transient();
    assert!(
        reason(&set, "v(c)")
            .contains("there is no signal \"v(c)\", only \"time\", \"v(a)\", \"v(b)\", \"i(v1)\", \"x\", \"@m1[gm]\", \"@c1[cap]\", \"v(net-1)\"")
    );
    for index in 0..5 {
        set.signals.push(signal(&format!("n{index}"), Quantity::Voltage, Values::Real(vec![0.0; 3])));
    }
    assert!(reason(&set, "v(c)").ends_with("\"v(net-1)\" and 5 more"));
    assert!(reason(&set, "V(A)").contains("There is \"v(a)\", and names are compared exactly"));
    assert!(reason(&set, "a").contains("There is \"v(a)\""));
    assert!(reason(&set, "v(v1)").contains("only"), "a voltage is no current");
    set.signals.push(signal("time", Quantity::Voltage, Values::Real(vec![0.0; 3])));
    assert!(reason(&set, "time*2").contains("more than one signal is called \"time\""));
    set.signals[1].values = Values::Real(vec![1.0]);
    assert!(reason(&set, "v(b)").contains("has 1 samples for 3 sweep points"));

    // A sweep that goes back has no slope, but every sample still has its value.
    let mut back = transient();
    back.sweep = sweep("time", Quantity::Time, &[0.0, 1.0, 0.5]);
    assert!(reason(&back, "deriv(v(a))").contains("not strictly monotonic"));
    assert_eq!(reals(&back, "v(a)*2"), [2.0, 4.0, 8.0]);
    let turning = [z(1.0, 0.0), z(0.0, 1.0), z(-1.0, 0.0)];
    let mut back = response(&[1.0, 2.0, 1.5], &[("v(a)", &turning)]);
    assert!(reason(&back, "unwrapped_phase_deg(v(a))").contains("not strictly monotonic"));
    back.sweep = sweep("frequency", Quantity::Frequency, &[1.0, 2.0, 3.0]);
    assert_eq!(reals(&back, "unwrapped_phase_deg(v(a))"), [0.0, 90.0, 180.0]);
    let mut none = transient();
    none.sweep = None;
    none.signals.iter_mut().for_each(|signal| signal.values = Values::Real(vec![2.0]));
    assert_eq!((reals(&none, "v(a)*3"), reals(&none, "1")), (vec![6.0], vec![1.0]));
    assert!(reason(&none, "integ(v(a))").contains("integ needs a sweep, and this result has none"));
    assert!(reason(&none, "v(a)/0").ends_with("2.0 / 0.0 is not a finite number"));
    none.sweep = sweep("time", Quantity::Time, &[]);
    assert!(reason(&none, "1").contains("the sweep has no points"));
    let one = WaveformSet { sweep: sweep("time", Quantity::Time, &[1.0]), ..none };
    assert!(reason(&one, "deriv(v(a))").contains("a derivative needs two points"));
    assert_eq!(reals(&one, "integ(v(a))"), [0.0]);
}

/// ngspice has the name `temp-sweep` for a temperature that `.dc` steps through.
#[test]
fn the_name_of_the_sweep_is_not_mistaken_or_hidden() {
    let mut set = transient();
    set.sweep = sweep("temp-sweep", Quantity::Other("temperature".into()), &[0.0, 25.0, 50.0]);
    assert!(reason(&set, "2*temp-sweep").contains("the result has a signal with the name \"temp-sweep\". Write it in single quotes"));
    assert_eq!(reals(&set, "2*'temp-sweep'"), [0.0, 50.0, 100.0]);
    set.sweep = sweep("step", Quantity::unknown(), &[0.0, 1.0, 2.0]);
    let answers = add_derived(&mut set, &derivations(&["step = 1"]));
    assert!(answers[0].as_ref().unwrap_err().to_string().contains("the result has \"step\", so the name \"step\" could mean that"));
}

/// The largest and the smallest numbers that there are, which leave the range as soon as they are squared.
#[test]
fn magnitudes_and_quotients_do_not_leave_the_range_on_the_way() {
    let (large, small) = (f64::MAX / 2.0, f64::from_bits(4));
    let set = response(&[1.0, 2.0, 3.0], &[("v(a)", &[z(large, -large), z(small, small), z(3e200, 4e200)])]);
    assert_eq!(complexes(&set, "v(a)/v(a)"), [z(1.0, 0.0); 3]);
    let magnitudes = reals(&set, "abs(v(a))");
    assert!(magnitudes[0] > f64::MAX / 1.5 && magnitudes[1] == f64::from_bits(6) && near(magnitudes[2] / 1e200, 5.0), "{magnitudes:?}");
}

/// The text is a calculation and the name of a signal, so neither is chosen.
#[test]
fn a_calculation_that_is_the_name_of_a_signal_is_refused() {
    let mut set = transient();
    for name in ["out", "out-1", "1", "v(a)/v(b)"] {
        set.signals.push(signal(name, Quantity::Voltage, Values::Real(vec![5.0; 3])));
    }
    assert_eq!((reals(&set, "2*out - 2"), reals(&set, "2*out-1.0")), (vec![8.0; 3], vec![9.0; 3]));
    assert!(reason(&set, "2*out-1").contains("at character 3 of the expression, \"out-1\": the result has a signal with the name \"out-1\""));
    assert_eq!((reals(&set, "2*'out-1'"), reals(&set, "2*out - 1.0")), (vec![10.0; 3], vec![9.0; 3]));
    assert!(reason(&set, "v(a)+1").contains("a signal with the name \"1\""));
    assert!(reason(&set, "v(a)/v(b)").contains("put blanks between its parts"));
    // With no signal for one of its parts, the quotes are still what helps.
    let mut set = transient();
    set.signals.push(signal("net-1", Quantity::Voltage, Values::Real(vec![5.0; 3])));
    assert!(reason(&set, "2*net-1").contains("the result has a signal with the name \"net-1\". Write it in single quotes"));
    assert_eq!(reals(&set, "v(a) / v(b)")[0], -0.5);
}

#[test]
fn a_derivation_has_a_name_of_its_own() {
    let gain = Derivation::parse(" Gain_1 =V(OUT)/v(in) ").unwrap();
    assert_eq!((gain.name(), gain.expression().text(), gain.to_string().as_str()), ("Gain_1", "V(OUT)/v(in)", "Gain_1 = V(OUT)/v(in)"));
    let lower = gain.in_lower_case();
    assert_eq!((lower.name(), lower.expression().names()), ("gain_1", &["v(out)".to_owned(), "v(in)".to_owned()][..]));
    for (text, expected) in [
        ("v(out)/v(in)", "expected a name, = and an expression, as in gain = v(out)/v(in)"),
        ("= 1", "\"\" cannot be the name of a derived signal"),
        ("v(x) = 1", "\"v(x)\" cannot be the name"),
        ("1a = 1", "cannot be the name"),
        ("a b = 1", "cannot be the name"),
        ("ä = 1", "cannot be the name"),
        ("abs = 1", "\"abs\" has a meaning of its own"),
        ("Max = 1", "has a meaning of its own"),
        ("pi = 3", "has a meaning of its own"),
        ("time = 1", "has a meaning of its own"),
        ("a =", "at the end of the expression: expected a number"),
        ("a = 1 = 2", "at character 3 of the expression, \"= 2\""),
    ] {
        let reason = Derivation::parse(text).expect_err(text).to_string();
        assert!(reason.contains(expected), "{text}: {reason}");
    }
    assert!(Derivation::parse(&format!("{} = 1", "a".repeat(LONGEST_NAME))).is_ok());
    let long = Derivation::parse(&format!("{} = 1", "a".repeat(5000))).unwrap_err().to_string();
    assert!(long.contains("at most 64 letters") && long.len() < 300, "{long}");
}

fn derivations(texts: &[&str]) -> Vec<Derivation> {
    texts.iter().map(|text| Derivation::parse(text).unwrap()).collect()
}

#[test]
fn a_list_of_derivations_is_checked_without_a_result() {
    let check = |texts: &[&str]| check_derivations(&derivations(texts)).map_err(|refusal| refusal.to_string());
    assert_eq!(check(&[]), Ok(()));
    assert_eq!(check(&["a = v(x)", "b = a*2", "c = a+b"]), Ok(()));
    assert!(check(&["a = 1", "a = 2"]).unwrap_err().contains("two derived signals have the name \"a\""));
    assert!(check(&["a = a+1"]).unwrap_err().contains("\"a\" is calculated from itself"));
    assert!(check(&["a = b", "b = 1"]).unwrap_err().contains("\"a\" uses \"b\", which is derived after it. Put \"b\" first"));
}

#[test]
fn a_list_of_derivations_is_checked_for_an_analysis() {
    let check = |texts: &[&str], sweep: Option<(&str, Quantity)>, complex: bool| {
        check_for_analysis(&derivations(texts), sweep, complex).map_err(|refusal| refusal.to_string())
    };
    let (time, frequency) = (|| Some(("time", Quantity::Time)), || Some(("frequency", Quantity::Frequency)));
    let response = ["gain = v(out)/v(in)", "ph = phase_deg(gain)", "level = db20(gain)", "slope = deriv(level)/frequency"];
    assert_eq!(check(&response, frequency(), true), Ok(()));
    // The real part of a gain that is real.
    let refused = check(&["gain = v(out)/v(in)", "part = re(gain)"], time(), false).unwrap_err();
    assert!(
        refused.contains("\"part\" cannot come from this analysis: at character 1 of the expression, \"re(gain)\": re needs complex"),
        "{refused}"
    );
    assert!(check(&["sum = v(a)+i(b)"], None, false).unwrap_err().contains("puts V and A together"));
    assert!(check(&["sum = v(a)+time"], time(), false).unwrap_err().contains("puts V and s together"));
    assert!(check(&["z = v(a)/i(b)", "sum = z+v(a)"], time(), false).unwrap_err().contains("puts ohm and V together"));
    assert!(check(&["area = integ(v(a))"], None, false).unwrap_err().contains("needs a sweep"));
    assert!(check(&["b = 1", "p = i(b)*v(a)"], time(), false).unwrap_err().contains("\"b\" cannot come from this analysis: the result has \"i(b)\""));
    // What is not known is not refused.
    for unknown in ["x = v(a)+@m1[id]", "x = i(b)+'v(@m1[gm])'", "x = v(a)+v1#branch", "x = 1/(v(a)-v(a))"] {
        assert_eq!(check(&[unknown], time(), false), Ok(()), "{unknown}");
    }
}

#[test]
fn derived_signals_are_beside_the_others_and_hide_none() -> Result<()> {
    let mut set = transient();
    set.signals.push(signal("i(load)", Quantity::Current, Values::Real(vec![0.0; 3])));
    let texts =
        ["sum = v(a)+v(b)", "bad = v(none)", "worse = bad*2", "double = sum*2", "a = 1", "load = 1", "x = 1", "sum = 1", "power = v(a)*i(v1)"];
    let answers = add_derived(&mut set, &derivations(&texts));
    let reasons: Vec<_> = answers.iter().map(|answer| answer.as_ref().map_err(ToString::to_string)).collect();
    for (index, expected) in [
        (1, "there is no signal \"v(none)\""),
        (2, "it uses \"bad\", which could not be derived"),
        (4, "the result has \"v(a)\", so the name \"a\" could mean that. Choose another name"),
        (5, "the result has \"i(load)\""),
        (6, "the result has \"x\""),
        (7, "the result has \"sum\""),
    ] {
        assert!(reasons[index].clone().unwrap_err().contains(expected), "{:?}", reasons[index]);
    }
    assert_eq!([0, 3, 8].map(|index| reasons[index].is_ok()), [true; 3]);
    let names: Vec<_> = set.signals[8..].iter().map(|signal| signal.name.as_str()).collect();
    assert_eq!(names, ["sum", "double", "power"]);
    let measurement = Measurement::Max { signal: "power".into() };
    assert_eq!((measure(&set, &measurement)?, measurement.unit(&set).as_deref()), (0.5, Some("W")));
    assert!(write_csv(&set)?.starts_with("time,v(a),v(b),i(v1),x,@m1[gm],@c1[cap],v(net-1),i(load),sum,double,power\n0.0,1.0,-2.0,"));
    Ok(())
}

#[test]
fn the_room_for_derived_signals_has_a_limit() {
    let set = response(&[1.0, 2.0], &[("v(a)", &[z(1.0, 0.0); 2])]);
    // Two complex numbers, two real ones, and two that would be refused if they were calculated.
    let list = derivations(&["a2 = v(a)*2", "b2 = abs(v(a))", "c2 = 1/0"]);
    let answers = |room: usize| {
        let mut set = set.clone();
        let answers = add_within(&mut set, &list, room);
        let short = |answer: &Result<()>| match answer {
            Ok(()) => "fits",
            Err(Refusal::Unsupported { reason, .. }) if reason.contains("more than 16777216 numbers. Derive fewer") => "too many",
            Err(_) => "calculated",
        };
        (answers.iter().map(short).collect::<Vec<_>>(), set.signals.len())
    };
    assert_eq!(answers(8), (vec!["fits", "fits", "calculated"], 3));
    assert_eq!(answers(7), (vec!["fits", "fits", "too many"], 3), "they are counted before they are calculated");
    assert_eq!(answers(5), (vec!["fits", "too many", "too many"], 2));
    assert_eq!(answers(3), (vec!["too many", "fits", "too many"], 2));
}

/// The transfer function of a low pass from an input that is neither 1 nor real, against `1/(1 + jwRC)`.
#[test]
fn the_gain_of_a_low_pass_has_its_bandwidth() {
    let corner = 1.0 / (TAU * 1e-6);
    let frequencies: Vec<f64> = (0..=600).map(|index| 1e3 * 10_f64.powf(f64::from(index) / 100.0)).collect();
    let transfer = |frequency: f64| {
        let ratio = frequency / corner;
        z(1.0 / (1.0 + ratio * ratio), -ratio / (1.0 + ratio * ratio))
    };
    let input = z(0.6, 0.8);
    let output: Vec<_> = frequencies
        .iter()
        .map(|&frequency| {
            let gain = transfer(frequency);
            z(gain.re * input.re - gain.im * input.im, gain.re * input.im + gain.im * input.re)
        })
        .collect();
    let mut set = response(&frequencies, &[("v(out)", &output), ("v(in)", &vec![input; frequencies.len()])]);
    let texts = ["gain = v(out)/v(in)", "level = db20(gain)", "ph = phase_deg(gain)"];
    assert!(add_derived(&mut set, &derivations(&texts)).iter().all(Result::is_ok));
    for (value, &frequency) in complexes(&set, "gain").iter().zip(&frequencies) {
        let expected = transfer(frequency);
        assert!((value.re - expected.re).hypot(value.im - expected.im) < 1e-15, "{value:?} is not {expected:?}");
    }
    let take = |measurement: Measurement| (measure(&set, &measurement).unwrap(), measurement.unit(&set).unwrap());
    let (bandwidth, unit) = take(Measurement::Bandwidth3Db { signal: "gain".into() });
    assert!((bandwidth / corner - 1.0).abs() < 1e-4 && unit == "Hz", "{bandwidth} is not {corner}");
    let crossing = crate::Crossing { signal: "level".into(), level: -20.0 * 2_f64.sqrt().log10(), edge: Edge::Falling };
    let (corner_of_level, unit) = take(Measurement::Crossing { crossing, after: None });
    assert!((corner_of_level / corner - 1.0).abs() < 1e-4 && unit == "Hz");
    let (phase, unit) = take(Measurement::ValueAt { signal: "ph".into(), at: corner });
    assert!((phase + 45.0).abs() < 0.01 && unit == "deg");
}

/// The bounds that the crate documentation gives for the line between two samples of a product and of a quotient.
#[test]
fn the_line_of_a_derived_signal_is_as_far_off_as_documented() {
    let (a, b) = ([2.0, 6.0], [1.0, 3.0]);
    let middle = |ends: [f64; 2]| f64::midpoint(ends[0], ends[1]);
    let product = [a[0] * b[0], a[1] * b[1]];
    assert_eq!(middle(product) - middle(a) * middle(b), (a[1] - a[0]) * (b[1] - b[0]) / 4.0);
    for step in 0..=100 {
        let position = f64::from(step) / 100.0;
        let on = |ends: [f64; 2]| ends[0] + (ends[1] - ends[0]) * position;
        let quotient = [a[0] / b[0], 5.0 / b[1]];
        let off = (on(quotient) - on([a[0], 5.0]) / on(b)).abs();
        assert!(off <= (quotient[1] - quotient[0]).abs() * (b[1] - b[0]) / b[0] / 4.0 + 1e-15, "{off} at {position}");
    }
}

/// Time for ten operations on 2^22 samples. Run it with `--release -- --ignored a_long_sweep --nocapture`.
#[test]
#[ignore = "takes time and memory"]
fn a_long_sweep_takes_a_moment() {
    let points = 1 << 22;
    let values = |scale: f64| (0..points).map(|index| scale * (f64::from(index) * 1e-3).sin() + 2.0).collect::<Vec<_>>();
    let set = WaveformSet {
        sweep: sweep("time", Quantity::Time, &(0..points).map(f64::from).collect::<Vec<_>>()),
        signals: vec![signal("v(a)", Quantity::Voltage, Values::Real(values(1.0))), signal("v(b)", Quantity::Voltage, Values::Real(values(0.5)))],
        ..WaveformSet::default()
    };
    for text in ["(v(a)-v(b))*(v(a)+v(b))/v(b)*2-v(a)*v(b)/3+1", "integ(deriv(v(a)))"] {
        let start = std::time::Instant::now();
        assert_eq!(reals(&set, text).len(), points as usize);
        println!("{text}: {:?}", start.elapsed());
    }
}

/// An expression as a tree, with a printer and an evaluation that share nothing with those of the crate.
#[derive(Debug, Clone)]
enum Tree {
    Number(&'static str, f64),
    Signal(usize),
    Minus(Box<Tree>),
    Two(char, Box<Tree>, Box<Tree>),
    One(&'static str, Box<Tree>),
    Pair(&'static str, Box<Tree>, Box<Tree>),
}

const NAMES: [&str; 4] = ["v(a)", "'b-1'", "x1.c", "time"];

fn tree(functions: &'static [&'static str], numbers: &'static [(&'static str, f64)], operators: &'static [char]) -> impl Strategy<Value = Tree> {
    let leaf =
        prop_oneof![prop::sample::select(numbers).prop_map(|(text, value)| Tree::Number(text, value)), (0..NAMES.len()).prop_map(Tree::Signal),];
    leaf.prop_recursive(6, 40, 2, move |inner| {
        let two = (prop::sample::select(operators), inner.clone(), inner.clone());
        prop_oneof![
            1 => inner.clone().prop_map(|a| Tree::Minus(Box::new(a))),
            4 => two.prop_map(|(operator, a, b)| Tree::Two(operator, Box::new(a), Box::new(b))),
            1 => (prop::sample::select(functions), inner.clone()).prop_map(|(name, a)| Tree::One(name, Box::new(a))),
            1 => (prop::sample::select(&["min", "max"][..]), inner.clone(), inner).prop_map(|(name, a, b)| Tree::Pair(name, Box::new(a), Box::new(b))),
        ]
    })
}

impl Tree {
    /// How strong the outermost operator binds: sums, products, a minus, powers, and what stands alone.
    fn level(&self) -> u8 {
        match self {
            Self::Two('+' | '-', ..) => 1,
            Self::Two('*' | '/', ..) => 2,
            Self::Minus(_) => 3,
            Self::Two(..) => 4,
            _ => 5,
        }
    }

    /// The text with the fewest parentheses that the rules of the crate documentation allow, and with blanks around the
    /// operators if `wide`.
    fn text(&self, wide: bool) -> String {
        let inside = |tree: &Tree, needs: bool| if needs { format!("({})", tree.text(wide)) } else { tree.text(wide) };
        let blank = if wide { " " } else { "" };
        match self {
            Self::Number(text, _) => (*text).to_owned(),
            Self::Signal(index) => NAMES[*index].to_owned(),
            Self::Minus(a) => format!("-{}", inside(a, matches!(a.level(), 1 | 2 | 4))),
            Self::Two('^', a, b) => format!("{}{blank}^{blank}{}", inside(a, a.level() < 5), inside(b, !matches!(b.level(), 3 | 5))),
            Self::Two(operator, a, b) => {
                format!("{}{blank}{operator}{blank}{}", inside(a, a.level() < self.level()), inside(b, b.level() <= self.level()))
            }
            Self::One(name, a) => format!("{name}({})", a.text(wide)),
            Self::Pair(name, a, b) => format!("{name}({},{blank}{})", a.text(wide), b.text(wide)),
        }
    }

    /// The value at one sample, or nothing if a step of the calculation has no finite one.
    fn value(&self, samples: &[f64]) -> Option<f64> {
        let value = match self {
            Self::Number(_, value) => *value,
            Self::Signal(index) => samples[*index],
            Self::Minus(a) => 0.0 - a.value(samples)?,
            Self::Two(operator, a, b) => {
                let (a, b) = (a.value(samples)?, b.value(samples)?);
                match operator {
                    '+' => a + b,
                    '-' => a - b,
                    '*' => a * b,
                    '/' if b == 0.0 => return None,
                    '/' => a / b,
                    _ if a < 0.0 && b != b.trunc() => return None,
                    _ => a.powf(b),
                }
            }
            Self::One(name, a) => {
                let a = a.value(samples)?;
                match *name {
                    "abs" => {
                        if a < 0.0 {
                            0.0 - a
                        } else {
                            a
                        }
                    }
                    "sqrt" | "ln" | "log10" | "db10" | "db20" if a == 0.0 && *name != "sqrt" => return None,
                    "sqrt" | "ln" | "log10" | "db10" if a < 0.0 => return None,
                    "sqrt" => a.sqrt(),
                    "ln" => a.ln(),
                    "log10" => a.log10(),
                    "db10" => 10.0 * a.log10(),
                    "db20" => 20.0 * a.abs().log10(),
                    _ => a.exp(),
                }
            }
            Self::Pair(name, a, b) => {
                let (a, b) = (a.value(samples)?, b.value(samples)?);
                if (*name == "min") == (a < b) { a } else { b }
            }
        };
        value.is_finite().then_some(value)
    }

    /// The same for complex numbers whose operations are exact, with the real functions left out.
    fn complex(&self, samples: &[Complex]) -> Complex {
        match self {
            Self::Number(_, value) => z(*value, 0.0),
            Self::Signal(index) => samples[*index],
            Self::Minus(a) => Complex { re: -a.complex(samples).re, im: -a.complex(samples).im },
            Self::Two(operator, a, b) => {
                let (a, b) = (a.complex(samples), b.complex(samples));
                match operator {
                    '+' => z(a.re + b.re, a.im + b.im),
                    '-' => z(a.re - b.re, a.im - b.im),
                    // (a + jb)(c + jd) by three products.
                    _ => {
                        let (first, last) = (a.re * b.re, a.im * b.im);
                        z(first - last, (a.re + a.im) * (b.re + b.im) - first - last)
                    }
                }
            }
            Self::One(_, a) | Self::Pair(_, a, _) => a.complex(samples),
        }
    }

    fn has_a_pair_or_function(&self) -> bool {
        match self {
            Self::Number(..) | Self::Signal(_) => false,
            Self::Minus(a) => a.has_a_pair_or_function(),
            Self::Two(_, a, b) => a.has_a_pair_or_function() || b.has_a_pair_or_function(),
            Self::One(..) | Self::Pair(..) => true,
        }
    }

    fn is_complex(&self) -> bool {
        match self {
            Self::Number(..) => false,
            Self::Signal(index) => *index != 3,
            Self::Minus(a) | Self::One(_, a) => a.is_complex(),
            Self::Two(_, a, b) | Self::Pair(_, a, b) => a.is_complex() || b.is_complex(),
        }
    }
}

const NUMBERS: [(&str, f64); 7] = [("0", 0.0), ("2", 2.0), ("1.5k", 1500.0), ("1e-3", 1e-3), ("3m", 3e-3), ("pi", PI), (".5", 0.5)];
const WHOLE: [(&str, f64); 4] = [("0", 0.0), ("1", 1.0), ("2", 2.0), ("3e0", 3.0)];

fn sample() -> impl Strategy<Value = f64> {
    prop_oneof![4 => -10.0..10.0_f64, 1 => Just(0.0), 1 => (-300..300_i32, 1.0..10.0_f64).prop_map(|(power, value)| value * 10_f64.powi(power))]
}

fn unknown(name: &str, values: Values) -> Signal {
    signal(name, Quantity::unknown(), values)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Written and read back, every expression has the value that a recursive evaluation of its tree gives, bit for bit.
    #[test]
    fn real_expressions_agree_with_their_tree(
        tree in tree(&["abs", "sqrt", "ln", "log10", "db10", "db20", "exp"], &NUMBERS, &['+', '-', '*', '/', '^']),
        rows in prop::collection::vec([sample(), sample(), sample(), sample()], 1..5),
        wide in any::<bool>(),
    ) {
        let column = |index: usize| rows.iter().map(|row| row[index]).collect::<Vec<_>>();
        let set = WaveformSet {
            sweep: Some(Sweep { name: "time".into(), quantity: Quantity::unknown(), attributes: Vec::new(), values: column(3) }),
            signals: vec![
                unknown("v(a)", Values::Real(column(0))),
                unknown("b-1", Values::Real(column(1))),
                unknown("x1.c", Values::Real(column(2))),
            ],
            ..WaveformSet::default()
        };
        let text = tree.text(wide);
        let expected: Option<Vec<f64>> = rows.iter().map(|row| tree.value(row)).collect();
        match (derive(&set, &text), expected) {
            (Ok(Signal { values: Values::Real(values), .. }), Some(expected)) => prop_assert_eq!(values, expected, "{}", text),
            // A sum of decibels and a logarithm is refused whatever they are, and so are decibels of decibels.
            (Err(refusal), _) if refusal.to_string().contains("this puts ") || refusal.to_string().contains(" of a value in dB") => {
                prop_assert!(["db", "ln", "log", "exp"].iter().any(|function| text.contains(function)), "{}: {}", text, refusal);
            }
            (Err(refusal), None) => prop_assert!(refusal.to_string().contains("is not a finite number at point"), "{}: {}", text, refusal),
            (answer, expected) => prop_assert!(false, "{}: {:?} is not {:?}", text, answer, expected),
        }
    }

    #[test]
    fn complex_expressions_agree_with_their_tree(
        tree in tree(&["abs"], &WHOLE, &['+', '-', '*']).prop_filter("only operators", |tree| !tree.has_a_pair_or_function() && tree.is_complex()),
        samples in prop::array::uniform4((-3..=3_i32, -3..=3_i32)),
    ) {
        let mut samples = samples.map(|(re, im)| z(f64::from(re), f64::from(im)));
        samples[3].im = 0.0;
        let set = WaveformSet {
            sweep: Some(Sweep { name: "time".into(), quantity: Quantity::unknown(), attributes: Vec::new(), values: vec![samples[3].re] }),
            signals: ["v(a)", "b-1", "x1.c"].iter().zip(samples).map(|(name, sample)| unknown(name, Values::Complex(vec![sample]))).collect(),
            ..WaveformSet::default()
        };
        // Whole numbers this small are exact, in the three products of the tree too.
        let expected = tree.complex(&samples);
        prop_assume!(expected.re.hypot(expected.im) < 1e12);
        prop_assert_eq!(complexes(&set, &tree.text(false)), vec![expected]);
    }

    /// A quotient of any size: `q*b` divided by `b` is `q` again.
    #[test]
    fn complex_quotients_have_the_whole_range(
        q in [-10.0..10.0_f64, 0.1..10.0],
        b in [0.1..10.0_f64, -10.0..10.0],
        (scale_q, scale_b) in (-400..400_i32, -500..500_i32),
    ) {
        let (q, b) = (z(q[0], q[1]), z(b[0], b[1]));
        let (large_q, large_b) = (2_f64.powi(scale_q), 2_f64.powi(scale_b));
        let product = z((q.re * b.re - q.im * b.im) * large_q * large_b, (q.re * b.im + q.im * b.re) * large_q * large_b);
        prop_assume!(product.re.is_finite() && product.im.is_finite());
        let set = response(&[1.0], &[("v(a)", &[product]), ("v(b)", &[z(b.re * large_b, b.im * large_b)])]);
        let quotient = complexes(&set, "v(a)/v(b)")[0];
        let off = (quotient.re / large_q - q.re).hypot(quotient.im / large_q - q.im);
        prop_assert!(off <= 1e-14 * q.re.hypot(q.im), "{:?} is not {:?} times 2^{}", quotient, q, scale_q);
    }

    /// Measured in other units, a voltage is another number. A result has to change as its unit says.
    #[test]
    fn a_unit_says_how_a_result_scales(
        // A signal takes the place of the numbers, whose unit nobody knows.
        tree in tree(&["abs", "sqrt", "deriv", "integ"], &[("i(c)", 0.0)], &['+', '-', '*', '*', '/', '/']),
        rows in prop::collection::vec([0.5..4.0_f64, 0.5..4.0, 0.5..4.0], 2..5),
    ) {
        let text = tree.text(false).replace("x1.c", "i(c)");
        let set = |volt: f64, ampere: f64, second: f64| {
            let column = |index: usize, scale: f64| Values::Real(rows.iter().map(|row| row[index] * scale).collect());
            WaveformSet {
                sweep: sweep("time", Quantity::Time, &(1..=rows.len()).map(|index| index as f64 * second).collect::<Vec<_>>()),
                signals: vec![
                    signal("v(a)", Quantity::Voltage, column(0, volt)),
                    signal("b-1", Quantity::Voltage, column(1, volt)),
                    signal("i(c)", Quantity::Current, column(2, ampere)),
                ],
                ..WaveformSet::default()
            }
        };
        let (Ok(one), Ok(other)) = (derive(&set(1.0, 1.0, 1.0), &text), derive(&set(2.0, 8.0, 0.25), &text)) else { return Ok(()) };
        if let Some(unit) = one.quantity.product() {
            let factor = [2_f64, 8.0, 0.25].iter().zip(unit.powers).map(|(scale, power)| scale.powi(power.into())).product::<f64>();
            let (Values::Real(one), Values::Real(other)) = (one.values, other.values) else { panic!("{text}") };
            for (one, other) in one.iter().zip(other) {
                prop_assert!((one * factor - other).abs() <= 1e-9 * other.abs().max(1e-3 * factor), "{} in {}: {} and {}", text, unit, one, other);
            }
        }
    }

    /// The slope at a sample lies between those of the lines beside it, and the slopes of a parabola and of a line are exact
    /// but for rounding. The integral over the sweep is what the average is taken from.
    #[test]
    fn slopes_and_areas_are_those_of_the_lines(
        steps in prop::collection::vec((0.1..2.0_f64, -5.0..5.0_f64), 2..12),
        (a, b, c) in (-3.0..3.0_f64, -3.0..3.0_f64, -3.0..3.0_f64),
        descending in any::<bool>(),
    ) {
        let mut at = 0.0;
        let mut points = Vec::new();
        for (step, _) in &steps {
            at += if descending { -step } else { *step };
            points.push(at);
        }
        let values: Vec<f64> = steps.iter().map(|(_, value)| *value).collect();
        let mut set = WaveformSet {
            sweep: sweep("time", Quantity::Time, &points),
            signals: vec![
                signal("v(a)", Quantity::Voltage, Values::Real(values.clone())),
                signal("v(b)", Quantity::Voltage, Values::Real(points.iter().map(|x| (a * x + b) * x + c).collect())),
            ],
            ..WaveformSet::default()
        };
        let slopes: Vec<f64> = points.windows(2).zip(values.windows(2)).map(|(x, y)| (y[1] - y[0]) / (x[1] - x[0])).collect();
        let derived = reals(&set, "deriv(v(a))");
        prop_assert_eq!((derived[0], derived[derived.len() - 1]), (slopes[0], slopes[slopes.len() - 1]));
        for (pair, value) in slopes.windows(2).zip(&derived[1..]) {
            prop_assert!(pair[0].min(pair[1]) <= *value && *value <= pair[0].max(pair[1]));
        }
        let parabola = reals(&set, "deriv(v(b))");
        for (x, slope) in points.iter().zip(&parabola).take(points.len() - 1).skip(1) {
            prop_assert!((slope - (2.0 * a * x + b)).abs() < 1e-10, "{} at {}", slope, x);
        }
        let area = reals(&set, "integ(v(a))");
        set.signals.push(signal("area", Quantity::unknown(), Values::Real(area.clone())));
        let average = measure(&set, &Measurement::Average { signal: "v(a)".into() }).unwrap();
        prop_assert!((area[area.len() - 1] - average * (points[points.len() - 1] - points[0])).abs() < 1e-10);
        prop_assert_eq!(area[0], 0.0);
    }

    /// Words in any order are refused or give a finite value for each sample, over real and complex signals.
    #[test]
    fn words_in_any_order_give_finite_values_or_a_refusal(
        words in prop::collection::vec(prop::sample::select(&[
            "v(a)", "v(b)", "i(v1)", "x", "time", "frequency", "0", "2", "1meg", "pi", "+", "-", "*", "/", "^", "(", ")", ")", ",", "abs(", "re(", "im(",
            "phase_deg(", "unwrapped_phase_deg(", "db10(", "db20(", "sqrt(", "exp(", "ln(", "min(", "deriv(", "integ(", "'v(net-1)'", " ", "\u{e9}",
        ][..]), 1..12),
    ) {
        let text = words.concat();
        let complex = response(&[1.0, 2.0, 4.0], &[("v(a)", &[z(0.0, 0.0), z(-1.0, 0.0), z(1e200, 1e200)]), ("v(b)", &[z(1.0, -1.0); 3]), ("i(v1)", &[z(0.0, 2.0); 3])]);
        for set in [transient(), complex] {
            let Ok(signal) = derive(&set, &text) else { continue };
            prop_assert_eq!(signal.values.len(), 3, "{}", text);
            prop_assert!(crate::samples::check_signal(WHAT, &signal, 3).is_ok(), "{}", text);
        }
    }

    /// Turns of less than half a circle are all found again.
    #[test]
    fn a_phase_goes_on_beyond_180(start in -179.0..180.0_f64, steps in prop::collection::vec(-179.0..179.0_f64, 0..20)) {
        let mut phases = vec![start];
        for step in steps {
            phases.push(phases[phases.len() - 1] + step);
        }
        let values: Vec<_> = phases.iter().map(|phase| z(3.0 * phase.to_radians().cos(), 3.0 * phase.to_radians().sin())).collect();
        let frequencies: Vec<_> = (1..=values.len()).map(|index| index as f64).collect();
        let set = response(&frequencies, &[("v(a)", &values)]);
        let (wrapped, unwrapped) = (reals(&set, "phase_deg(v(a))"), reals(&set, "unwrapped_phase_deg(v(a))"));
        for ((phase, wrapped), unwrapped) in phases.iter().zip(wrapped).zip(unwrapped) {
            prop_assert!((unwrapped - phase).abs() < 1e-9, "{} is not {}", unwrapped, phase);
            prop_assert!(wrapped > -180.0 && wrapped <= 180.0 && ((wrapped - phase) / 360.0 - ((wrapped - phase) / 360.0).round()).abs() < 1e-9);
        }
    }
}
