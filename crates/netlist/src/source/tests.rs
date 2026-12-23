use super::*;

fn read(line: &str, dialect: Dialect) -> Result<DeviceInstance> {
    read_source(line.chars().next().unwrap().to_ascii_uppercase(), line, dialect)
}

/// The stimulus of `V1 a 0` and `rest` in ngspice.
#[track_caller]
fn stimulus(rest: &str) -> Stimulus {
    let device = read(&format!("V1 a 0 {rest}"), Dialect::Ngspice).unwrap_or_else(|refusal| panic!("{rest}: {refusal}"));
    assert_eq!((device.name.as_str(), device.terminals.join(" ").as_str(), &device.value, &device.model), ("V1", "a 0", &None, &None));
    device.stimulus.unwrap()
}

/// The time function of a card that has nothing else.
#[track_caller]
fn function(rest: &str) -> TimeFunction {
    let Stimulus { dc: None, ac: None, function: Some(function) } = stimulus(rest) else { panic!("{rest} gave {:?}", stimulus(rest)) };
    function
}

#[track_caller]
fn refused(line: &str, dialect: Dialect, reason: &str) {
    let refusal = read(line, dialect).expect_err(line).to_string();
    assert!(refusal.contains(reason), "{line:?} gave {refusal}");
}

fn some(text: &str) -> Option<String> {
    Some(text.into())
}

#[test]
fn dc_and_ac_values_stand_in_any_order_and_form() {
    let expected = |dc: Option<&str>, ac: Option<[&str; 2]>| Stimulus {
        dc: dc.map(str::to_owned),
        ac: ac.map(|[magnitude, phase]| AcStimulus { magnitude: magnitude.into(), phase: phase.into() }),
        function: None,
    };
    for (rest, dc, ac) in [
        ("", None, None),
        ("5", Some("5"), None),
        ("DC 5", Some("5"), None),
        ("dc=5", Some("5"), None),
        ("Dc = {vdd * 2}", Some("{vdd * 2}"), None),
        ("'vdd'", Some("'vdd'"), None),
        ("vdd", Some("vdd"), None),
        ("dc vdd", Some("vdd"), None),
        ("-.5m AC 1", Some("-.5m"), Some(["1", "0"])),
        ("ac 1 90 dc 5", Some("5"), Some(["1", "90"])),
        ("5 ac = 2 45", Some("5"), Some(["2", "45"])),
        ("ac=1,-90", None, Some(["1", "-90"])),
        ("ac {a} , {p}", None, Some(["{a}", "{p}"])),
        ("AC", None, Some(["1", "0"])),
        ("AC DC 5", Some("5"), Some(["1", "0"])),
        ("ac 1 p", None, Some(["1", "p"])),
        ("ac {a},p dc v", Some("v"), Some(["{a}", "p"])),
    ] {
        assert_eq!(stimulus(rest), expected(dc, ac), "{rest}");
    }
}

/// Each argument by its documented position, and only the ones that are given.
#[test]
fn time_functions_take_their_arguments_by_position() {
    let (initial, pulsed) = ("0".to_owned(), "1.8".to_owned());
    let pulse = TimeFunction::Pulse {
        initial: initial.clone(),
        pulsed: pulsed.clone(),
        delay: some("1n"),
        rise: some("2n"),
        fall: some("3n"),
        width: some("4n"),
        period: some("9n"),
    };
    for rest in ["PULSE(0 1.8 1n 2n 3n 4n 9n)", "pulse ( 0 1.8 1n 2n 3n 4n 9n )", "Pulse 0 1.8 1n 2n 3n 4n 9n", "PULSE(0,1.8,1n , 2n,3n 4n 9n)"] {
        assert_eq!(function(rest), pulse, "{rest}");
    }
    let short = TimeFunction::Pulse {
        initial: initial.clone(),
        pulsed: pulsed.clone(),
        delay: some("1n"),
        rise: None,
        fall: None,
        width: None,
        period: None,
    };
    assert_eq!(function("PULSE(0 1.8 1n)"), short);

    let (offset, amplitude) = ("0.9".to_owned(), "{a}".to_owned());
    let sine = TimeFunction::Sine {
        offset: offset.clone(),
        amplitude: amplitude.clone(),
        frequency: some("1meg"),
        delay: some("1u"),
        damping: some("1e3"),
        phase: some("30"),
    };
    assert_eq!(function("SIN(0.9 {a} 1meg 1u 1e3 30)"), sine);
    let short = TimeFunction::Sine { offset, amplitude, frequency: None, delay: None, damping: None, phase: None };
    assert_eq!(function("sin 0.9 {a}"), short);

    let exponential = TimeFunction::Exponential {
        initial,
        pulsed,
        rise_delay: "1n".into(),
        rise_constant: some("2n"),
        fall_delay: some("30n"),
        fall_constant: some("4n"),
    };
    assert_eq!(function("EXP(0 1.8 1n 2n 30n 4n)"), exponential);

    let points = vec![("0".into(), "0".into()), ("1n".into(), "{v}".into())];
    let line = |repeat_from, delay| TimeFunction::PiecewiseLinear { points: points.clone(), repeat_from, delay };
    assert_eq!(function("PWL(0 0 1n {v})"), line(None, None));
    assert_eq!(function("pwl 0,0 1n,{v}"), line(None, None));
    assert_eq!(function("PWL(0 0 1n {v}) r=0"), line(some("0"), None));
    assert_eq!(function("PWL(0 0 1n {v}) TD = 2n R=-1"), line(some("-1"), some("2n")));
    // What follows the function belongs to the source again.
    assert_eq!(stimulus("PWL(0 0 1n {v}) td=1n dc 3"), Stimulus { dc: some("3"), ac: None, function: Some(line(None, some("1n"))) });
}

/// `freq`, `file` and others are words of ngspice on the rest of the card. In parentheses it takes them for parameters.
#[test]
fn a_parameter_may_have_any_name_that_is_no_part_of_a_source() {
    for name in ["freq", "z0", "file", "am", "sffm", "external", "td", "r", "m"] {
        let TimeFunction::Sine { frequency, .. } = function(&format!("SIN(0 1 {name})")) else { panic!("{name}") };
        assert_eq!(frequency.as_deref(), Some(name));
    }
    // ngspice 42 reads some of these as the start of the next part, even in parentheses, and stops at others.
    for name in ["dc", "ac", "pulse", "sin", "exp", "pwl", "pwr"] {
        refused(&format!("V1 a 0 SIN(0 1 {name})"), Dialect::Ngspice, "stands where an argument or the closing parenthesis");
    }
    refused("V1 a 0 SIN 0 1 freq", Dialect::Ngspice, "the source function or parameter \"freq\"");
}

/// ngspice 42 puts the value in place of a name only after a blank, and passes over one straight after a parenthesis.
#[test]
fn a_name_is_written_where_ngspice_finds_it() {
    for (rest, written) in [
        ("PULSE(lo hi 1n)", " PULSE( lo hi 1n)"),
        ("SIN( _lo hi )", " SIN( _lo hi)"),
        ("PWL(t 0 2n hi) td=t", " PWL( t 0 2n hi) td=t"),
        ("PULSE(0 hi)", " PULSE(0 hi)"),
        ("EXP({lo} hi 1n)", " EXP({lo} hi 1n)"),
        ("dc=lo ac 1,p", " DC lo AC 1 p"),
    ] {
        assert_eq!(stimulus(rest).render(), written, "{rest}");
    }
}

/// ngspice 42 passes over each of these in silence, reads it in its own way or stops.
#[test]
fn what_is_not_certain_on_a_source_is_refused() {
    let ngspice = Dialect::Ngspice;
    for (rest, reason) in [
        ("DC", "the DC value should be a number or an expression in braces, and there is nothing"),
        ("DC AC 1", "the DC value should be a number"),
        ("1 2", "\"2\" stands where DC, AC or a time function belongs"),
        ("1 DC 2", "a second DC value"),
        ("AC 1 AC 2", "a second AC value"),
        ("AC 1 2 3", "\"3\" stands where"),
        ("AC 1,", "the AC phase should be a number"),
        ("AC mag", "\"mag\" is not a number; put a parameter in braces"),
        ("AC = mag 90", "\"mag\" is not a number; put a parameter in braces"),
        ("SIN(0 1 1meg) 5", "\"5\" stands where"),
        ("SIN(0 1) PULSE(0 1)", "a second time function"),
        ("PULSE(0)", "a time function with 1 arguments; expected PULSE("),
        ("PULSE()", "a time function with 0 arguments"),
        ("PULSE", "a time function with 0 arguments"),
        ("PULSE(0 1 0 1n 1n 1n 2n 5)", "the eighth argument of PULSE"),
        ("PULSE(0 1 0 1n 1n 1n 2n 5 6)", "a time function with 9 arguments"),
        ("SIN(0 1 1 0 0 0 0)", "a time function with 7 arguments"),
        ("SIN(0,,1)", "what follows a comma should be a number or an expression in braces, and there is \",\""),
        ("SIN(,0 1)", "\",\" stands where an argument or the closing parenthesis"),
        ("SIN(0 1", "the end of the card stands where"),
        ("SIN(0 1 x=2)", "\"x\" stands where an argument"),
        ("SIN((0) 1)", "\"(\" stands where an argument"),
        ("SIN(0 1))", "\")\" stands where DC"),
        ("(5)", "\"(\" stands where DC"),
        ("SIN=5", "the source function or parameter \"SIN\""),
        ("EXP(0 1)", "a time function with 2 arguments; expected EXP("),
        ("EXP(0 1 0 1n)", "the rise delay \"0\" of EXP: ngspice 42 takes 0 as TSTEP"),
        ("EXP(0 1 -1n 1n)", "the rise delay \"-1n\" of EXP"),
        ("EXP(0 1 {td} 1n)", "the rise delay \"{td}\" of EXP"),
        ("PWL(0 0 1n)", "a time function with 3 arguments; expected PWL(time value time value ...), and no file"),
        ("PWL()", "a time function with 0 arguments"),
        ("PWL file=\"a.txt\"", "neither a name nor a value"),
        ("PWL(0 0) r=0 r=1", "a second r"),
        ("PWL(0 0) td=", "td should be a number"),
        ("PULSE(0 1) td=1n", "the parameter \"td\" of a source"),
        ("SFFM(0 1 1meg 1 1k)", "the source function or parameter \"SFFM\""),
        ("AM(1 1 1k 1meg)", "the source function or parameter \"AM\""),
        ("TRNOISE(1m 1n 0 0)", "the source function or parameter \"TRNOISE\""),
        ("TRRANDOM(2 1n 0 1)", "the source function or parameter \"TRRANDOM\""),
        ("external", "the source function or parameter \"external\""),
        ("DISTOF1 1", "the source function or parameter \"DISTOF1\""),
        ("dc 0 portnum 1 z0 50", "the source function or parameter \"portnum\""),
        ("noise(1 2)", "the source function \"noise\""),
        ("m=2", "the parameter \"m\" of a source"),
        ("2k2", "\"2k2\" is not a SPICE number"),
        ("5A", "ambiguous"),
        ("a.b", "\"a.b\" stands where DC"),
        ("SIN(0 5A)", "ambiguous"),
    ] {
        refused(&format!("V1 a 0 {rest}"), ngspice, reason);
    }
    refused("V1", ngspice, "\"V1\" needs two nets after its name");
    refused("V1 a", ngspice, "\"V1\" needs two nets after its name");
    refused("V1 {a} 0", ngspice, "a name belongs");
    // A refusal says which source it is about.
    refused("Vin a 0 AM(1 1)", ngspice, "\"Vin\": the source function");
}

#[test]
fn only_a_current_source_has_a_multiplier() -> Result<()> {
    let device = read("i1 a b 1m M=3 ac 1", Dialect::Ngspice)?;
    assert_eq!((device.element, device.parameters.as_slice()), ('I', &[("M".to_owned(), "3".to_owned())][..]));
    assert_eq!(device.stimulus.map(|stimulus| stimulus.dc), Some(some("1m")));
    refused("I1 a b 1m m=3 M=2", Dialect::Ngspice, "a second m");
    refused("I1 a b 1m w=3", Dialect::Ngspice, "the parameter \"w\" of a source");
    refused("I1 a b PWL(0 0 1 1) r=0", Dialect::Ngspice, "r= after a PWL exists only for a voltage source in ngspice");
    Ok(())
}

#[test]
fn each_dialect_takes_only_what_it_has() {
    let spice3 = Dialect::Spice3;
    assert!(read("V1 a 0 DC {v} AC 1 SIN(0 1 1k 0 0)", spice3).is_ok());
    refused("V1 a 0 SIN(0 1 1k 0 0 90)", spice3, "the phase of a SIN, which SPICE3 does not have");
    refused("V1 a 0 PWL(0 0 1 1) r=0", spice3, "r= after a PWL exists only for a voltage source in ngspice");
    refused("V1 a 0 vdd", spice3, "\"vdd\" is not a number; put a parameter in braces");
    refused("V1 a 0 5", Dialect::Cdl, "\"V1\" would be a V or I source, which is not read in CDL");
}

/// The values in order, by name, and the same places again for writing.
#[test]
fn every_value_is_listed_once_in_the_order_of_the_card() {
    for (rest, names) in [
        (
            "DC 1 AC 2 3 PULSE(4 5 6 7 8 9 10)",
            "DC value,AC magnitude,AC phase,initial value,pulsed value,delay,rise time,fall time,pulse width,period",
        ),
        ("DC 1 SIN(2 3 4 5 6 7)", "DC value,offset,amplitude,frequency,delay,damping,phase"),
        ("EXP(1 2 3 4 5 6)", "initial value,pulsed value,rise delay,rise time constant,fall delay,fall time constant"),
        ("PWL(1 2 3 4) r=5 td=6", "time of a point,value of a point,time of a point,value of a point,r,td"),
    ] {
        let mut stimulus = stimulus(rest);
        let (found, texts): (Vec<_>, Vec<_>) = stimulus.texts().into_iter().map(|(name, text)| (name, text.clone())).unzip();
        assert_eq!(found.join(","), names);
        assert_eq!(texts, (1..=texts.len()).map(|number| number.to_string()).collect::<Vec<_>>());
        assert_eq!(stimulus.texts_mut().into_iter().map(|text| text.clone()).collect::<Vec<_>>(), texts);
    }
}
