use proptest::prelude::*;

use super::*;

const COUNTER: &str = "$date\n  December 21, 2026\n$end\n$version Some simulator 1.0 $end\n$comment two\nlines $end\n$timescale 10 ns $end\n\
     $scope module top $end\n$var wire 1 ! clk $end\n$scope task run $end\n$var reg 4 \" count [3:0] $end\n$upscope $end\n\
     $scope module dut $end\n$var wire 1 ! clock $end\n$var wire 1 # bit [2] $end\n$var real 64 % level $end\n$var event 1 & tick $end\n\
     $upscope $end\n$upscope $end\n$enddefinitions $end\n#5\n$dumpvars\n0!\nbx \"\nz#\nr1.5 %\n$end\n#10\n1!\nb101 \"\n1&\n#10\n1&\nB1x \"\n\
     $comment marker $end\n#20\n$dumpoff\nx!\nbx \"\nx#\nx&\n$end\n#30\n$dumpon\n0!\nbz01 \"\n0#\nR-2e3 %\n$end\n#40\n$dumpoff\nx!\n$end\n#50\n";

fn text(value: Option<TraceValue>) -> Option<String> {
    value.map(|value| match value {
        TraceValue::Real(value) => value.to_string(),
        TraceValue::Logic(value) => value
            .states()
            .map(|state| match state {
                Logic::Zero => '0',
                Logic::One => '1',
                Logic::X => 'x',
                Logic::Z => 'z',
            })
            .collect(),
    })
}

fn at(set: &DigitalSet, name: &str, time: u64) -> Option<String> {
    let variable = set.variables.iter().find(|variable| variable.name == name).expect("a declared variable");
    text(set.traces[variable.trace].at(time))
}

/// One module with a scalar `a` (code `!`), an 8-bit `v` (`"`) and a real `r` (`#`), then `body`.
fn dump(body: &str) -> String {
    format!("$timescale 1ns $end\n$var wire 1 ! a $end\n$var wire 8 \" v $end\n$var real 64 # r $end\n$enddefinitions $end\n{body}")
}

fn reason(text: &str) -> String {
    read_vcd(text).expect_err("the dump must be refused").to_string()
}

#[test]
fn reads_declarations_scopes_and_aliases() -> Result<()> {
    let set = read_vcd(COUNTER)?;
    assert_eq!((&set.dates[..], &set.versions[..]), (&["December 21, 2026".to_string()][..], &["Some simulator 1.0".to_string()][..]));
    assert_eq!(set.comments, ["two\nlines", "marker"]);
    assert_eq!(set.timescale_fs, Some(10_000_000));
    let paths: Vec<_> = set.variables.iter().map(|variable| (set.scope_path(variable).join("."), variable.name.as_str())).collect();
    let expected = [("top", "clk"), ("top.run", "count"), ("top.dut", "clock"), ("top.dut", "bit"), ("top.dut", "level"), ("top.dut", "tick")];
    assert_eq!(paths, expected.map(|(scope, name)| (scope.to_string(), name)));
    assert_eq!(set.scopes[1], Scope { kind: ScopeKind::Task, name: "run".into(), parent: Some(0) });
    assert_eq!(set.variables[1].range, Some(BitRange { msb: 3, lsb: 0 }));
    assert_eq!(set.variables[3].range, Some(BitRange { msb: 2, lsb: 2 }));
    assert_eq!((set.variables[4].kind, set.variables[4].size), (VariableKind::Real, 64));
    // `clk` and `clock` are one net under two names.
    assert_eq!(set.variables[0].trace, set.variables[2].trace);
    assert_eq!(set.traces.len(), 5);
    Ok(())
}

#[test]
fn reads_changes_sections_and_gaps() -> Result<()> {
    let set = read_vcd(COUNTER)?;
    assert_eq!(at(&set, "clk", 4), None, "nothing is known before the first change");
    assert_eq!(at(&set, "clk", 9).as_deref(), Some("0"));
    assert_eq!(at(&set, "count", 5).as_deref(), Some("xxxx"));
    assert_eq!(at(&set, "count", 10).as_deref(), Some("001x"), "the last change at a time wins");
    assert_eq!(at(&set, "bit", 19).as_deref(), Some("z"));
    assert_eq!(at(&set, "clock", 25).as_deref(), Some("x"));
    assert_eq!(at(&set, "count", 35).as_deref(), Some("zz01"));
    assert_eq!((at(&set, "level", 29).as_deref(), at(&set, "level", 30).as_deref()), (Some("1.5"), Some("-2000")));
    assert_eq!(set.gaps, [DumpGap { from: 20, until: Some(30) }, DumpGap { from: 40, until: None }]);
    assert_eq!(set.end, Some(50));
    // Both triggers of the event at time 10 are kept.
    let tick = &set.traces[set.variables[5].trace];
    assert_eq!(tick.times(), [10, 10, 20]);
    assert_eq!(text(tick.value(1)).as_deref(), Some("1"));
    assert_eq!(tick.value(3), None);
    Ok(())
}

#[test]
fn extends_vectors_on_the_left() -> Result<()> {
    for (written, expected) in [
        ("1", "00000001"),
        ("0", "00000000"),
        ("x", "xxxxxxxx"),
        ("Z", "zzzzzzzz"),
        ("x1", "xxxxxxx1"),
        ("z0", "zzzzzzz0"),
        ("0x", "0000000x"),
        ("00z1", "000000z1"),
        ("1x", "0000001x"),
        ("10101010", "10101010"),
    ] {
        let set = read_vcd(&dump(&format!("#0\nb{written} \"\n")))?;
        assert_eq!(at(&set, "v", 0).as_deref(), Some(expected), "{written}");
        // The same value written out in full is the same value.
        assert_eq!(read_vcd(&dump(&format!("#0\nb{expected} \"\n")))?, set);
    }
    Ok(())
}

/// A few bytes cannot make the reader expand millions of bits or repeat a deep path.
#[test]
fn wide_vectors_and_deep_scopes_stay_small() -> Result<()> {
    let mut wide = format!("$var reg {} ! huge $end\n$enddefinitions $end\n", u32::MAX);
    wide.push_str(&"b0 !\n".repeat(10_000));
    let set = read_vcd(&wide)?;
    let Recorded::Logic { digits, .. } = &set.traces[0].values else { panic!("a logic trace") };
    assert_eq!(digits.len(), 10_000);
    let Some(TraceValue::Logic(value)) = set.traces[0].at(0) else { panic!("a recorded value") };
    assert_eq!((value.width(), value.states().take(3).collect::<Vec<_>>()), (u32::MAX, vec![Logic::Zero; 3]));

    let depth = 20_000;
    let deep = format!("{}$enddefinitions $end\n", "$scope module m $end $var wire 1 ! a $end\n".repeat(depth));
    let set = read_vcd(&deep)?;
    assert_eq!(set.variables.last().map(|variable| set.scope_path(variable).len()), Some(depth));
    Ok(())
}

/// A wrong unit would scale every time in the dump.
#[test]
fn every_timescale_is_exact() -> Result<()> {
    let mut unit_fs = 1;
    for unit in ["fs", "ps", "ns", "us", "ms", "s"] {
        for number in [1, 10, 100] {
            let set = read_vcd(&format!("$timescale {number}{unit} $end $enddefinitions $end"))?;
            assert_eq!(set.timescale_fs, Some(number * unit_fs), "{number} {unit}");
        }
        unit_fs *= 1000;
    }
    Ok(())
}

#[test]
fn every_scope_and_variable_type_keeps_its_name() -> Result<()> {
    for kind in ["begin", "fork", "function", "module", "task"] {
        let set = read_vcd(&format!("$scope {kind} s $end $enddefinitions $end"))?;
        assert_eq!(format!("{:?}", set.scopes[0].kind).to_lowercase(), kind);
    }
    let kinds = "event integer parameter real realtime reg supply0 supply1 time tri triand trior trireg tri0 tri1 wand wire wor";
    for kind in kinds.split(' ') {
        let set = read_vcd(&format!("$var {kind} 1 ! a $end $enddefinitions $end"))?;
        assert_eq!(format!("{:?}", set.variables[0].kind).to_lowercase(), kind);
        assert_eq!(matches!(set.traces[0].values, Recorded::Real(_)), kind.starts_with("real"), "{kind}");
    }
    Ok(())
}

#[test]
fn accepts_what_the_grammar_allows() -> Result<()> {
    // Changes before any time marker are at the start of simulation.
    let set = read_vcd(&dump("$dumpvars 1! $end\n#3\n0!\n"))?;
    assert_eq!((at(&set, "a", 0).as_deref(), at(&set, "a", 3).as_deref()), (Some("1"), Some("0")));
    // The largest time, a repeated time, a value split over lines and a non-finite real.
    let set = read_vcd(&dump("#18446744073709551615\n#18446744073709551615\nb1\n\"\nrnan #\n"))?;
    assert_eq!(set.end, Some(u64::MAX));
    assert_eq!(at(&set, "r", u64::MAX).as_deref(), Some("NaN"));
    let set = read_vcd("$scope module open $end\n$var wire 2 ab n[1:0] $end\n$var wire 2 $ m [ -1 : 0 ] $end\n$enddefinitions $end")?;
    assert_eq!((set.variables[0].name.as_str(), set.variables[0].range), ("n[1:0]", None));
    assert_eq!(set.variables[1].range, Some(BitRange { msb: -1, lsb: 0 }));
    assert_eq!((set.timescale_fs, set.end), (None, None));
    assert_eq!(read_vcd("$timescale\n\t100s\n$end\n$enddefinitions $end")?.timescale_fs, Some(100_000_000_000_000_000));
    // A comment is free text, whatever it quotes. The standard's own example names a system task in `$version`.
    let set = read_vcd("$version V 1.0 $dumpfile(\"a.vcd\") $end\n$comment was $timescale 1 ps, $var wire 1 $end\n$enddefinitions $end")?;
    assert_eq!((&set.versions[0][..], &set.comments[0][..]), ("V 1.0 $dumpfile(\"a.vcd\")", "was $timescale 1 ps, $var wire 1"));
    // Turning dumping off twice is one gap.
    assert_eq!(read_vcd(&dump("#1\n$dumpoff $end\n#2\n$dumpoff $end\n#3\n$dumpon $end\n"))?.gaps, [DumpGap { from: 1, until: Some(3) }]);
    Ok(())
}

#[test]
fn refuses_malformed_declarations_with_the_line() {
    for (text, expected) in [
        ("", "line 1: the file ends before $enddefinitions"),
        ("\n\n$date today $end\n", "line 4: the file ends before $enddefinitions"),
        ("\nhello\n", "line 2: expected a declaration, found \"hello\""),
        ("\n$attrbegin misc $end\n", "line 2: the declaration \"$attrbegin\""),
        ("\n$comment never closed\n\n", "line 2: $comment has no $end"),
        ("$timescale 2 ns $end", "line 1: \"2 ns\" is not a timescale"),
        ("$timescale 1 $end", "\"1\" is not a timescale"),
        ("$timescale 1ns $end\n$timescale 1ns $end", "line 2: a second $timescale"),
        ("$scope module $end", "$scope needs a type and one name"),
        ("$scope interface i $end", "the scope type \"interface\""),
        ("$upscope $end", "$upscope outside every scope"),
        ("$var wire 1 ! $end", "$var needs a type, a size, an identifier code and a name"),
        ("$var logic 1 ! a $end", "the variable type \"logic\""),
        ("$var wire 0 ! a $end", "the size \"0\" is not from 1"),
        ("$var wire 4294967296 ! a $end", "the size \"4294967296\" is not from 1"),
        ("$var wire +1 ! a $end", "the size \"+1\" is not from 1"),
        ("$var wire 1 \u{e9} a $end", "is not printable ASCII"),
        ("$var wire 8 ! a [6:0] $end", "the select \"[6:0]\" does not have the declared 8 bits"),
        ("$var wire 1 ! a [7 0] $end", "\"[7 0]\" is not a bit-select or part-select"),
        ("$var wire 1 ! a b $end", "\"b\" is not a bit-select or part-select"),
        ("$var wire 1 ! a $end\n$var wire 2 ! b $end", "line 2: the identifier code \"!\" is declared again"),
        ("$var wire 64 ! a $end\n$var real 64 ! b $end", "line 2: the identifier code \"!\" is declared again"),
        ("$var real 64 ! a $end\n$var wire 64 ! b $end", "line 2: the identifier code \"!\" is declared again"),
        ("$enddefinitions now $end", "unexpected text in $enddefinitions"),
        // Read as free text, these would drop the time unit or the scope without a word.
        ("\n$date today\n$timescale 1ps $end\n$enddefinitions $end", "line 2: the text of $date runs into \"$timescale\""),
        ("$version one\n$scope module top $end\n$enddefinitions $end", "line 1: the text of $version runs into \"$scope\""),
        ("$version one$end\n$timescale 1ps $end\n$enddefinitions $end", "line 1: the text of $version runs into \"one$end\""),
        ("$comment one$end\n$timescale 1ps $end\n$enddefinitions $end", "line 1: the text of $comment runs into \"one$end\""),
    ] {
        let reason = reason(text);
        assert!(reason.contains(expected), "{text:?}: {reason}");
    }
}

#[test]
fn refuses_malformed_changes_with_the_line() {
    for (body, expected) in [
        ("#5\n#4\n", "line 7: time 4 comes after time 5"),
        ("#-1\n", "line 6: \"#-1\" is not a time below 2^64"),
        ("#+5\n", "line 6: \"#+5\" is not a time below 2^64"),
        ("#18446744073709551616\n", "is not a time below 2^64"),
        ("#\n", "is not a time below 2^64"),
        ("#1\n1?\n", "line 7: the identifier code \"?\" is not declared"),
        ("#1\n1 !\n", "line 7: the identifier code \"\" is not declared"),
        ("#1\n2!\n", "line 7: expected a value change, found \"2!\""),
        ("#1\nb12 \"\n", "line 7: the value \"12\", which is not made of 0, 1, x and z"),
        ("#1\nb \"\n", "line 7: a vector value without digits"),
        ("#1\nb101010101 \"\n", "line 7: 9 digits for a variable of 8 bits"),
        ("#1\n1\"\n", "line 7: a scalar change for a vector variable"),
        ("#1\nb1 #\n", "line 7: a logic value for a real variable"),
        ("#1\n1#\n", "line 7: a logic value for a real variable"),
        ("#1\nr1.0 !\n", "line 7: a real value for a logic variable"),
        ("#1\nr1.0.0 #\n", "line 7: the malformed real number \"1.0.0\""),
        ("#1\nr1e400 #\n", "line 7: the malformed real number \"1e400\""),
        ("#1\nb1\n", "line 7: the value \"b1\" has no identifier code"),
        ("#1\n$dumpvars\n1!\n", "line 7: $dumpvars has no $end"),
        ("#1\n$dumpvars\n1!\n#2\n", "line 9: \"#2\" inside $dumpvars, which has no $end yet"),
        ("#1\n$end\n", "line 7: $end closes nothing"),
        ("#1\n$dumpports 1! $end\n", "line 7: the simulation keyword \"$dumpports\""),
        ("#1\n$comment one$end\n#2\n1!\n$comment two $end\n", "line 7: the text of $comment runs into \"one$end\""),
        ("#1\n$dumpoff x! $end\n#2\n1!\n", "line 9: a value change while dumping is off"),
        ("#1\n$dumpoff $end\n$dumpall 1! $end\n", "line 8: a value change while dumping is off"),
        // Each could be the start of a longer time or identifier code.
        ("#1", "line 6: the file ends without a newline after \"#1\""),
        ("#1\n1!", "line 7: the file ends without a newline after \"!\""),
        ("#1\nb1 \"", "line 7: the file ends without a newline"),
    ] {
        let reason = reason(&dump(body));
        assert!(reason.contains(expected), "{body:?}: {reason}");
    }
}

#[test]
fn a_hand_built_scope_loop_still_ends() {
    let looped = |parent| Scope { kind: ScopeKind::Module, name: "m".into(), parent: Some(parent) };
    let set = DigitalSet { scopes: vec![looped(1), looped(0)], ..DigitalSet::default() };
    let variable = |scope| Variable { scope: Some(scope), name: "a".into(), kind: VariableKind::Wire, size: 1, range: None, trace: 0 };
    assert_eq!(set.scope_path(&variable(1)), ["m", "m"]);
    assert!(set.scope_path(&variable(9)).is_empty());
}

/// A change of a 5-bit signal, as (time step, signal, states from the left, digits the writer may drop).
fn change() -> impl Strategy<Value = (u64, usize, Vec<char>, bool)> {
    (0_u64..3, 0_usize..3, prop::collection::vec(prop::sample::select(vec!['0', '1', 'x', 'z']), 5), any::<bool>())
}

/// The shortest text that left extension turns back into `states`.
fn abbreviate(states: &[char]) -> String {
    let mut text: String = states.iter().collect();
    while let [first, second, ..] = text.as_bytes()
        && (first == second && *first != b'1' || (*first, *second) == (b'0', b'1'))
    {
        text.remove(0);
    }
    text
}

proptest! {
    #[test]
    fn signals_replay_the_simulated_states(changes in prop::collection::vec(change(), 0..24)) {
        let mut dumped = String::from("$timescale 1ps $end\n");
        for signal in 0..3 {
            dumped += &format!("$var reg 5 s{signal} n{signal} [4:0] $end\n");
        }
        dumped += "$enddefinitions $end\n#0\n";
        let mut time = 0;
        let mut model = vec![[None::<String>, None, None]];
        for (step, signal, states, short) in &changes {
            time += step;
            model.resize_with(time as usize + 1, || [None, None, None]);
            let full: String = states.iter().collect();
            dumped += &format!("#{time}\nb{} s{signal}\n", if *short { abbreviate(states) } else { full.clone() });
            model[time as usize][*signal] = Some(full);
        }
        let set = read_vcd(&dumped)?;
        for signal in 0..3 {
            let mut state = None;
            for (time, changed) in model.iter().enumerate() {
                state = changed[signal].clone().or(state);
                prop_assert_eq!(&at(&set, &format!("n{signal}"), time as u64), &state);
            }
        }
    }

    #[test]
    fn arbitrary_text_never_panics(body in "[ -~\n]{0,64}", words in "([$#bBrR01xXzZ!\"]{1,3}[ \n]){0,24}", any in "\\PC{0,32}") {
        let _ = read_vcd(&body);
        let _ = read_vcd(&any);
        let _ = read_vcd(&dump(&body));
        let _ = read_vcd(&dump(&words));
        let _ = read_vcd(&dump(&any));
    }
}
