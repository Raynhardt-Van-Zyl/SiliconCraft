use proptest::prelude::*;

use super::*;

const TRANSIENT: &str = "Title: * rc step\nDate: Mon Dec 21 10:00:00  2026\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 3\n\
     No. Points: 2       \nCommand: version 45\nVariables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\n\t2\ti(v1)\tcurrent\nValues:\n \
     0\t0.000000000000000e+00\n\t1.000000000000000e+00\n\t-2.500000000000000e-03\n\n 1\t1.000000000000000e-09\n\t9.990000000000000e-01\n\tnan\n\n";

fn real(values: &Values) -> &[f64] {
    match values {
        Values::Real(values) => values,
        Values::Complex(_) => panic!("expected real values"),
    }
}

fn header(flags: &str, variables: &str, points: &str, table: &str) -> String {
    format!("Title: t\nPlotname: p\nFlags: {flags}\nNo. Variables: {variables}\nNo. Points: {points}\nVariables:\n{table}")
}

fn binary(header: &str, numbers: &[f64]) -> Vec<u8> {
    let mut bytes = format!("{header}Binary:\n").into_bytes();
    bytes.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
    bytes
}

fn reason(bytes: &[u8]) -> String {
    read_ngspice_raw(bytes).expect_err("the file must be refused").to_string()
}

#[test]
fn reads_an_ascii_transient_with_its_metadata() -> Result<()> {
    let sets = read_ngspice_raw(TRANSIENT.as_bytes())?;
    let [set] = &sets[..] else { panic!("expected one plot") };
    assert_eq!((set.title.as_str(), set.date.as_str()), ("* rc step", "Mon Dec 21 10:00:00  2026"));
    assert_eq!((set.analysis.as_str(), &set.commands[..]), ("Transient Analysis", &["version 45".to_string()][..]));
    let sweep = set.sweep.as_ref().expect("a transient has a sweep");
    assert_eq!((sweep.name.as_str(), &sweep.quantity, &sweep.values[..]), ("time", &Quantity::Time, &[0.0, 1e-9][..]));
    assert_eq!(set.signals.iter().map(|signal| signal.name.as_str()).collect::<Vec<_>>(), ["v(out)", "i(v1)"]);
    assert_eq!(set.signals[0].quantity.unit().as_deref(), Some("V"));
    assert_eq!(real(&set.signals[0].values), [1.0, 0.999]);
    let current = real(&set.signals[1].values);
    assert!(current[0] == -0.0025 && current[1].is_nan(), "a recorded NaN is kept");
    // Windows line ends mean the same.
    let windows = read_ngspice_raw(TRANSIENT.replace('\n', "\r\n").as_bytes())?;
    assert_eq!(windows[0].title, set.title);
    assert_eq!(windows[0].signals[0], set.signals[0]);
    Ok(())
}

#[test]
fn reads_mixed_plots_and_keeps_complex_data_and_attributes() -> Result<()> {
    let table = " 0 frequency frequency grid=3\n 1 v(out) voltage\n 2 z impedance color=red dims=2\n";
    let mut bytes = binary(&header("complex", "3", "2", table), &[1.0, 0.0, 0.5, -0.5, 7.0, 8.0, 10.0, 0.0, 0.1, -0.2, 9.0, 1.0]);
    bytes.extend(b"\n");
    bytes.extend(TRANSIENT.as_bytes());
    bytes.extend(header("complex", "1", "1", "0 pole(1) pole\n").as_bytes());
    bytes.extend(b"Values:\n0 -1.5,2\n");
    let sets = read_ngspice_raw(&bytes)?;
    assert_eq!(sets.len(), 3);
    let sweep = sets[0].sweep.as_ref().expect("an AC analysis has a sweep");
    assert_eq!((&sweep.values[..], &sweep.attributes[..]), (&[1.0, 10.0][..], &["grid=3".to_string()][..]));
    let out = Values::Complex(vec![Complex { re: 0.5, im: -0.5 }, Complex { re: 0.1, im: -0.2 }]);
    assert_eq!(sets[0].signals[0].values, out);
    assert_eq!(sets[0].signals[1].quantity, Quantity::Other("impedance".into()));
    assert_eq!(sets[0].signals[1].attributes, ["color=red", "dims=2"]);
    assert_eq!(sets[1].analysis, "Transient Analysis");
    assert_eq!(sets[2].sweep, None);
    assert_eq!(sets[2].signals[0].values, Values::Complex(vec![Complex { re: -1.5, im: 2.0 }]));
    Ok(())
}

/// Variable 0 of an operating point is a result, and taking it for a sweep would hide it.
#[test]
fn only_a_real_sweep_variable_becomes_the_sweep() -> Result<()> {
    let one = |variable: &str| read_ngspice_raw(&binary(&header("real", "2", "1", &format!("0 {variable}\n1 i(v1) current\n")), &[1.8, 2.0]));
    let point = &one("v(out) voltage")?[0];
    assert!(point.sweep.is_none());
    assert_eq!(real(&point.signals[0].values), [1.8]);
    for sweep in ["time time", "frequency frequency", "v-sweep voltage"] {
        let set = &one(sweep)?[0];
        assert_eq!(set.sweep.as_ref().map(|sweep| sweep.values.clone()), Some(vec![1.8]), "{sweep}");
        assert_eq!(set.signals.len(), 1);
    }
    // The name of a swept voltage can be wrapped. An operating point can have a node called that.
    let wrapped = |plot: &str| {
        let header = header("real", "2", "1", "0 v(v-sweep) voltage\n1 v(out) voltage\n").replace("Plotname: p", &format!("Plotname: {plot}"));
        read_ngspice_raw(&binary(&header, &[1.8, 0.9]))
    };
    assert_eq!(wrapped("DC transfer characteristic")?[0].sweep.as_ref().map(|sweep| sweep.values.clone()), Some(vec![1.8]));
    assert_eq!(wrapped("Operating Point")?[0].signals.len(), 2);
    let empty = &read_ngspice_raw(&binary(&header("real", "2", "0", "0 time time\n1 v voltage\n"), &[]))?[0];
    assert_eq!(empty.sweep.as_ref().map(|sweep| sweep.values.len()), Some(0));
    Ok(())
}

#[test]
fn the_first_variable_may_share_the_table_line() -> Result<()> {
    let text = "Title: t\nPlotname: p\nFlags: real\nNo. Variables: 2\nNo. Points: 1\nVariables: 0 time time\n1 v voltage\nValues:\n0 1 2\n";
    assert_eq!(real(&read_ngspice_raw(text.as_bytes())?[0].signals[0].values), [2.0]);
    Ok(())
}

#[test]
fn refuses_counts_the_file_cannot_hold_before_allocating() {
    let table = "0 time time\n1 v voltage\n";
    for points in ["3", "1000000000000000", "9223372036854775807", "18446744073709551615"] {
        assert!(reason(&binary(&header("real", "2", points, table), &[0.0; 4])).contains("cannot hold"), "{points}");
        assert!(reason(format!("{}Values:\n0 1 2\n", header("real", "2", points, table)).as_bytes()).contains("cannot hold"), "{points}");
    }
    assert!(reason(&binary(&header("real", "18446744073709551615", "2", table), &[0.0; 4])).contains("expected variable 2"));
    assert!(reason(&binary(&header("real", "2", "18446744073709551616", table), &[0.0; 4])).contains("is not a count"));
    assert!(reason(&binary(&header("real", "2", "-1", table), &[0.0; 4])).contains("is not a count"));
    // Data the header does not announce is not skipped either: ngspice leaves 0 in a broken run.
    assert!(matches!(
        read_ngspice_raw(&binary(&header("real", "2", "0", table), &[1.0; 4])),
        Err(Refusal::Invalid { .. } | Refusal::Unsupported { .. })
    ));
    assert!(matches!(
        read_ngspice_raw(&binary(&header("real", "2", "1", table), &[1.0; 4])),
        Err(Refusal::Invalid { .. } | Refusal::Unsupported { .. })
    ));
}

/// `Title: t` is eight bytes: exactly the number that the first plot lacks. The rest of the second
/// plot is a complete plot without a title.
#[test]
fn missing_binary_numbers_are_not_taken_from_the_next_plot() {
    let next = binary(&header("real", "1", "1", "0 time time\n"), &[0.0]);
    let join = |numbers: &[f64]| [binary(&header("real", "1", "2", "0 time time\n"), numbers), next.clone()].concat();
    assert_eq!(read_ngspice_raw(&join(&[0.0, 1.0])).map(|sets| sets.len()), Ok(2));
    let short = join(&[0.0]);
    let position = short.len() - next.len() + "Title: t\n".len();
    assert!(reason(&short).contains(&format!("at byte {position}, expected the \"Title:\" line of another plot")), "{}", reason(&short));
}

#[test]
fn refuses_malformed_and_unsupported_files_with_the_position() {
    let table = "0 time time\n1 v voltage\n";
    let values = |data: &str| format!("{}Values:\n{data}", header("real", "2", "2", table));
    let start = values("").len();
    for (text, expected) in [
        (String::new(), "at byte 0, the file holds no plot".to_string()),
        (" \n\n".into(), "at byte 0, the file holds no plot".into()),
        ("GARBAGE\n".into(), "at byte 0, expected a header line, found \"GARBAGE\"".into()),
        ("Title: t\nOffset: 1.0\n".into(), "at byte 9, the header field \"Offset\"".into()),
        ("Title: t\nTitle: u\n".into(), "at byte 9, the plot header repeats \"Title: u\"".into()),
        ("Title: t\n".into(), "at byte 9, the file ends inside a plot header".into()),
        (header("real forward", "1", "1", ""), "at byte 21, the flag \"forward\"".into()),
        (header("real unpadded", "1", "1", ""), "at byte 21, an unpadded plot".into()),
        (header("real complex", "1", "1", ""), "at byte 21, the plot header repeats".into()),
        (header("padded", "1", "1", ""), "at byte 21, the flags name neither".into()),
        (header("real", "0", "1", ""), "the plot has no variables".into()),
        (header("real", "2", "1", "0 time time\n2 v voltage\n"), "expected variable 1, found \"2 v voltage\"".into()),
        (header("real", "2", "1", "0 time time\n1 v\n"), "variable 1 needs a name and a type".into()),
        (header("real", "2", "1", "0 time time\n1 a - b voltage\n"), "variable 1 has an unexpected word \"b\"".into()),
        (header("real", "2", "6", "0 time time\n1 v voltage dims=2,2\n"), "variable \"v\" with \"dims=2,2\" for 6 points".into()),
        (header("real", "2", "6", "0 time time\n1 v voltage dims=x\n"), "variable \"v\" with \"dims=x\" for 6 points".into()),
        (header("real", "2", "6", "0 time time\n1 v voltage scale=other\n"), "variable \"v\" with its own sweep \"other\"".into()),
        (header("real", "2", "6", "0 time time scale=other\n1 v voltage\n"), "variable \"time\" with its own sweep \"other\"".into()),
        (format!("{}Values:\n0 1,0 5\n", header("complex", "2", "1", table)), "\"5\" is not a value of \"v\"".into()),
        (format!("{}Data:\n", header("real", "2", "2", table)), "expected \"Values:\" or \"Binary:\", found \"Data:\"".into()),
        (values("0 0 1\n2 1 1\n"), format!("at byte {}, expected the index of point 1, found \"2\"", start + 6)),
        (values("0 0 1\n1 1 x\n"), format!("at byte {}, \"x\" is not a value of \"v\"", start + 10)),
        (values("0 0 1\n1 1 1e999\n"), format!("at byte {}, \"1e999\" is not a value of \"v\"", start + 10)),
        (values("0 0 1\n1 1 1,0\n"), format!("at byte {}, \"1,0\" is not a value of \"v\"", start + 10)),
        (values("0 0 1.5\n1 1    \n"), "the file ends inside the values".into()),
        (values("0 0 1\n1 1 25"), format!("at byte {}, the file ends without a newline after a number", start + 10)),
        (values("0 0 1\n1 1 1\n2 2 1\n"), format!("at byte {}, expected a header line, found \"2 2 1\"", start + 12)),
    ] {
        let reason = reason(text.as_bytes());
        assert!(reason.contains(&expected), "{text:?}: {reason}");
    }
    assert!(reason(b"Title: caf\xe9\n").contains("at byte 10, bytes that are not UTF-8 text"));
    // What ngspice 42 leaves in memory there and writes to the file.
    let ngspice = binary(&header("complex", "1", "2", "0 frequency frequency grid=3\n"), &[1.0, 5.19e-310, 2.0, 4.87e-310]);
    let sets = read_ngspice_raw(&ngspice).expect("an AC analysis");
    assert_eq!(sets[0].sweep.as_ref().map(|sweep| &sweep.values[..]), Some(&[1.0, 2.0][..]));
    for imaginary in [1e-30, -1e-30, f64::MIN_POSITIVE, f64::NAN] {
        let bent = binary(&header("complex", "1", "2", "0 frequency frequency\n"), &[1.0, 0.0, 2.0, imaginary]);
        assert!(reason(&bent).contains("the sweep \"frequency\" has an imaginary part at point 1"), "{imaginary}");
    }
}

/// Each of these lines settles what the numbers mean, so nothing stands in for a missing one.
#[test]
fn refuses_a_plot_without_a_line_that_its_data_need() {
    let text = format!("{}Values:\n0 1 2\n", header("real", "2", "1", "0 time time\n1 v voltage\n"));
    assert!(read_ngspice_raw(text.as_bytes()).is_ok());
    for (field, line) in
        [("Plotname", "Plotname: p\n"), ("Flags", "Flags: real\n"), ("No. Variables", "No. Variables: 2\n"), ("No. Points", "No. Points: 1\n")]
    {
        let reason = reason(text.replace(line, "").as_bytes());
        assert!(reason.contains(&format!("the plot has no {field:?} line before its variables")), "{field}: {reason}");
    }
}

#[test]
fn a_shared_scale_and_full_dimensions_are_accepted() -> Result<()> {
    let table = "0 v-sweep voltage\n1 i current scale=v-sweep dims=2,3\n";
    let set = &read_ngspice_raw(&binary(&header("real padded", "2", "6", table), &[0.5; 12]))?[0];
    assert_eq!(set.signals[0].attributes, ["scale=v-sweep", "dims=2,3"]);
    Ok(())
}

#[derive(Debug, Clone)]
struct Plot {
    complex: bool,
    ascii: bool,
    /// Samples point by point.
    points: Vec<Vec<(f64, f64)>>,
    variables: usize,
}

fn number() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<u64>().prop_map(f64::from_bits).prop_filter("NaN never equals itself", |value| !value.is_nan()),
        (-9_i32..9).prop_map(f64::from)
    ]
}

fn plot() -> impl Strategy<Value = Plot> {
    (any::<bool>(), any::<bool>(), 1_usize..4, 1_usize..5).prop_flat_map(|(complex, ascii, variables, points)| {
        let sample = (number(), number());
        prop::collection::vec(prop::collection::vec(sample, variables), points).prop_map(move |mut points| {
            for point in &mut points {
                point[0].1 = 0.0;
            }
            Plot { complex, ascii, points, variables }
        })
    })
}

fn encode(plot: &Plot) -> Vec<u8> {
    let table: String =
        (0..plot.variables).map(|index| if index == 0 { "\t0\ttime\ttime\n".into() } else { format!("\t{index}\tv({index})\tvoltage\n") }).collect();
    let flags = if plot.complex { "complex" } else { "real" };
    let header = header(flags, &plot.variables.to_string(), &plot.points.len().to_string(), &table);
    if plot.ascii {
        let mut text = format!("{header}Values:\n");
        for (index, point) in plot.points.iter().enumerate() {
            text += &format!(" {index}");
            for (re, im) in point {
                text += &if plot.complex { format!("\t{re:e},{im:e}\n") } else { format!("\t{re:e}\n") };
            }
        }
        text.into_bytes()
    } else {
        let numbers: Vec<f64> = plot.points.iter().flatten().flat_map(|&(re, im)| if plot.complex { vec![re, im] } else { vec![re] }).collect();
        binary(&header, &numbers)
    }
}

proptest! {
    #[test]
    fn every_number_survives_in_either_encoding(plots in prop::collection::vec(plot(), 1..4), blank in 0_usize..3) {
        let bytes: Vec<u8> = plots.iter().flat_map(|plot| [encode(plot), vec![b'\n'; blank]].concat()).collect();
        let sets = read_ngspice_raw(&bytes)?;
        prop_assert_eq!(sets.len(), plots.len());
        for (set, plot) in sets.iter().zip(&plots) {
            let sweep: Vec<f64> = plot.points.iter().map(|point| point[0].0).collect();
            prop_assert_eq!(set.sweep.as_ref().map(|sweep| &sweep.values), Some(&sweep));
            prop_assert_eq!(set.signals.len(), plot.variables - 1);
            for (index, signal) in set.signals.iter().enumerate() {
                let samples = plot.points.iter().map(|point| point[index + 1]);
                let expected = if plot.complex {
                    Values::Complex(samples.map(|(re, im)| Complex { re, im }).collect())
                } else {
                    Values::Real(samples.map(|(re, _)| re).collect())
                };
                prop_assert_eq!(&signal.values, &expected);
            }
        }
    }

    #[test]
    fn no_truncated_plot_is_accepted(plot in plot(), cut in any::<prop::sample::Index>()) {
        let bytes = encode(&plot);
        prop_assert!(read_ngspice_raw(&bytes).is_ok());
        prop_assert!(read_ngspice_raw(&bytes[..cut.index(bytes.len())]).is_err());
    }

    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..64), text in "[ -~\n]{0,64}") {
        let _ = read_ngspice_raw(&bytes);
        let _ = read_ngspice_raw(&[header("real", "1", "3", "0 time time\n").as_bytes(), b"Values:\n", text.as_bytes()].concat());
        let _ = read_ngspice_raw(&[header("complex", "2", "1", "").as_bytes(), text.as_bytes()].concat());
    }
}
