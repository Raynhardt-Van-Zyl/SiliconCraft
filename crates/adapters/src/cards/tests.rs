use proptest::prelude::*;

use super::*;

fn refusal(text: impl AsRef<[u8]>, role: Role) -> String {
    let text = text.as_ref();
    check(text, role, "the text").expect_err(&format!("{:?} must be refused", String::from_utf8_lossy(text))).to_string()
}

#[test]
fn accepts_a_testbench() -> Result<()> {
    let testbench = "* sources\nVdd vdd 0 1.8\nVin in 0 PULSE(0 1.8 0 10p\n+ 10p 1n 2n)\r\n\n  Cload out 0 {cl} ; the load\nB1 x 0 V=v(out)*2\n\
        E1 y 0 out 0 2\n.param cl=1f vt='26m*2'\n.options reltol=1e-4 METHOD = gear savecurrents\n.option temp=27 scale=1.0u, gmin=1e-20 reltol='1m*2' vntol={vt}\n.ic v(out)=0\n\
        .save v(out) i(Vdd) @m1[id]\n.temp 27\n.global vdd\n.func f(x) {x*2}\n*#### banner ####\n* note";
    // The banner has no letters after its *#.
    assert!(refusal(testbench, Role::Circuit).contains("line 17"), "a word after *# makes a command");
    assert_eq!(check(testbench.replace(" banner ", "").as_bytes(), Role::Circuit, "the testbench")?, ["v(out)", "i(vdd)", "@m1[id]"]);
    Ok(())
}

#[test]
fn accepts_models_with_sections_and_foreign_comments() -> Result<()> {
    let mut models = b"* mobility in cm\xb2/Vs\n.LIB TT\n.param dvt=0\n.model nch.1 NMOS(level=54\n* a note between lines\n+ vth0=0.4)\n\
        .if (w > 1u)\n.model d1 d is=1e-15\n.else\n.model d1 d is=2e-15\n.endif\n.endl TT\n.lib ss\n.endl\n"
        .to_vec();
    models.extend(b".subckt inv in out vdd vss\nM1 out in vss vss nch w=1u l=0.18u\nXp out in vdd vdd pfet\n.ends inv\n");
    assert_eq!(check(&models, Role::Models, "the models")?, ["tt", "ss"]);
    for kind in MODEL_TYPES {
        check(format!(".model m {kind}").as_bytes(), Role::Models, "the models")?;
    }
    Ok(())
}

/// Every way we know to make ngspice start a program or touch a file.
#[test]
fn refuses_whatever_could_run_or_read_something() {
    let cases: [(&str, &str); 38] = [
        (".control\nshell calc\n.endc", "line 1 of the text: a control block"),
        ("r1 1 0 1k\n  .CONTROL", "line 2 of the text: a control block"),
        (".endc", "control block"),
        (".cont\n+rol", "not a card"),
        ("*#shell calc", "starts with *#"),
        ("  *#### shell", "starts with *#"),
        ("*ng_script", "*ng_script"),
        ("*NG_Script_with_params", "*ng_script"),
        (".include /etc/passwd", "reads another file"),
        (".INC x", "reads another file"),
        ("a1 [1] [2] prog", "code model"),
        ("Afile 1 src", "code model"),
        ("N1 d g s b osdi", "not an element"),
        ("U1 1 2 dig", "not an element"),
        (".model prog d_process(process_file=\"calc\")", "model type \"d_process\""),
        (".model prog\n+ D_COSIM (simulation=\"x.so\")", "model type \"d_cosim\""),
        (".model src filesource(file=\"x\")", "model type \"filesource\""),
        (".model m", "model type \"\""),
        // Fields also end at a comma, an equal sign or a parenthesis. `numd` models can write files.
        (".model m,numd d(level=1)", "model name \"m,numd\""),
        (".model m=filesource nmos", "model name"),
        (".model m(d_process nmos", "model name"),
        (".model \"m\"numd nmos", "model name"),
        (".model m numd,d", "model type \"numd\""),
        // Without the comments the type is on the second line.
        (".model m; nmos\n+ numd", "model name"),
        (".model m// nmos\n+ numd", "model name"),
        (".model m$ nmos\n+ numd", "model name"),
        (".model {m} nmos", "model name"),
        (".param x=`calc`", "backquote"),
        (".csparam x=1", "not a card"),
        (".hdl x.va", "not a card"),
        ("r1 1 0 1k\\\n.model m d", "backslash"),
        ("+ .control", "none before it"),
        ("r1 1 0 1k\n\n+a1 1 2 m", "continues a blank line"),
        ("r1 1 0 1k\n*\n+#shell calc", "continues a blank line or a comment"),
        ("r1 1 0 1k\n*#\n+shell calc", "continues a blank line or a comment"),
        ("r1 1 0 1k\n*##\n*\n+shell calc", "continues a blank line or a comment"),
        ("\"r1\" 1 0 1k", "not an element"),
        (".", "not a card"),
    ];
    for (text, expected) in cases {
        for role in [Role::Circuit, Role::Models] {
            let refusal = refusal(text, role);
            assert!(refusal.contains(expected), "{text:?}: {refusal}");
        }
    }
    for file in [".lib models.lib tt", ".lib \"a b\" tt", ".lib \"/etc/passwd\"tt", ".lib 'x'tt", ".lib x,tt", ".lib x=tt", ".lib {x}", ".lib"] {
        assert!(refusal(file, Role::Models).contains("reads another file"), "{file:?}");
    }
    assert!(refusal(".lib tt", Role::Circuit).contains("reads another file"));
    assert!(refusal(".save v(out) > /tmp/x", Role::Circuit).contains("only names of signals"));
}

/// ngspice 42 skips a line behind `$` or `//` as it does one behind `*`. A `;` ends the card above it, and ngspice 42 says nothing
/// of the `+` lines that follow.
#[test]
fn a_line_that_is_a_comment_is_skipped_or_refused() -> Result<()> {
    let text = "$ note\n.param a=1\n$ it's\n  // a (note\n\t$x\n+ b=2\n//\n$";
    let mut cards = Vec::new();
    each_card(text.as_bytes(), "the text", |card| {
        cards.push(card.to_owned());
        Ok(())
    })?;
    assert_eq!(cards, [".param a=1  b=2"]);
    assert_eq!(check(text.as_bytes(), Role::Models, "the text"), Ok(vec![]));
    for text in [".param a=1\n; note\n+ b=2", ".param a=1\n;", "r1 1 0 1k\n  ;note\n"] {
        assert!(refusal(text, Role::Models).contains("line 2 of the text: it starts with ; and ngspice 42 would lose the lines with +"), "{text:?}");
    }
    // What is refused in a card is refused here as well, and so is a card that would continue nothing.
    for (text, expected) in [("$ a \\", "backslash"), ("// `calc`", "backquote"), ("$ \u{b5}", "ASCII"), ("$ x\n+ y", "none before it")] {
        assert!(refusal(text, Role::Models).contains(expected), "{text:?}");
    }
    Ok(())
}

/// Another reader could take the comment for the file, and `tt` for its section.
#[test]
fn a_comment_on_a_section_is_refused_for_what_it_is() {
    for card in [".lib tt ; typical", ".lib tt $ typical", ".LIB tt // typical", ".lib tt;x"] {
        assert!(refusal(card, Role::Models).contains("line 1 of the text: another reader could take the comment for a file"), "{card}");
    }
}

/// ngspice 42 reads `tnom=27-2` as 27 and says nothing.
#[test]
fn a_sum_is_no_value_of_an_option() -> Result<()> {
    for value in ["27-2", "25-", "1e-3+1", "2.5e1-3"] {
        let refused = refusal(format!(".options tnom={value} reltol=1m"), Role::Circuit);
        assert!(refused.contains(&format!("the value {value:?} of the option \"tnom\" is neither a number")), "{refused}");
    }
    let values = ["27", "-2.5e1", "1E-3", "+.5", "1.", "1.0u", "1meg", "1e-12s", "{27-2}", "'27-2'"].map(|value| format!(".options tnom={value}\n"));
    check(values.concat().as_bytes(), Role::Circuit, "the text").map(drop)
}

/// ngspice reads `0` there, so `{2*(gnd)}` is 0 and a resistor with this model has a thousandth of an ohm.
#[test]
fn refuses_to_define_gnd_as_anything_but_a_net() -> Result<()> {
    for (card, kind) in [
        (".model GND r rsh=1", "the model"),
        (".subckt gnd a b", "the subcircuit"),
        (".subckt s a b w=1 gnd=2", "the parameter"),
        (".param w=1 Gnd = 2", "the parameter"),
        (".param gnd(x)='x'", "the parameter"),
        (".func gnd(x) {x}", "the function"),
        (".func gnd (x) {x}", "the function"),
    ] {
        for role in [Role::Circuit, Role::Models] {
            let refused = refusal(card, role);
            assert!(refused.contains(&format!("line 1 of the text: {kind} \"gnd\": ngspice replaces the word gnd by 0")), "{refused}");
        }
    }
    let nets = ".subckt gnd_cell a gnd\nR1 a gnd {w}\n.ends\n.param w='v(gnd)' gnd2=1\n.global gnd\n.ic v(gnd)=0\n.model gndx r\nRgnd a GND 1";
    check(nets.as_bytes(), Role::Circuit, "the text")?;
    // ngspice 42 reads none of these comments.
    for card in [".param w=3 ; gnd = 0", ".param w=3 $ gnd = 0", ".subckt s p vss // supply gnd = 0\n+ w=1 ; gnd=0\n.ends"] {
        for role in [Role::Circuit, Role::Models] {
            assert_eq!(check(card.as_bytes(), role, "the text"), Ok(vec![]), "{card}");
        }
    }
    assert!(refusal(".param w=3 ; a note\n+ gnd=5", Role::Circuit).contains("line 1 of the text: the parameter \"gnd\""));
    Ok(())
}

/// The names come from somebody else's file. A person or an agent reads the refusal.
#[test]
fn a_refusal_quotes_only_the_start_of_a_long_name() {
    let long = "x".repeat(100_000);
    for text in [
        format!(".model {long}, nmos"),
        format!(".model m {long}"),
        format!(".options {long}"),
        format!(".options temp={long}"),
        format!(".{long}"),
        format!("a{long}"),
        format!("n{long}"),
    ] {
        let refusal = refusal(&text, Role::Models);
        assert!(refusal.len() < 1000 && refusal.contains("line 1 of the text"), "{} bytes: {}", refusal.len(), &refusal[..200]);
    }
}

#[test]
fn refuses_bytes_that_readers_disagree_on() {
    for text in [&b"* a\r.control"[..], b"* a\x0c.control", b"r1 1 0 1k\0", b"* a\x1a", b"\x0c.control", b"r1 1 0 1k\r\r\n"] {
        assert!(refusal(text, Role::Models).contains("control character"), "{text:?}");
    }
    for text in ["\u{feff}r1 1 0 1k", "r1 1 0 1k\u{b5}", "\u{a0}.control"] {
        assert!(refusal(text, Role::Models).contains("other than ASCII"), "{text:?}");
    }
    assert!(refusal("*#\u{e9}", Role::Models).contains("starts with *#"));
}

#[test]
fn refuses_what_would_change_which_result_comes_back() {
    for card in [".tran 1n 10n", ".AC dec 10 1 1g", ".op", ".noise v(out) v1 dec 10 1 1g"] {
        assert!(refusal(card, Role::Circuit).contains("is an analysis"), "{card:?}");
    }
    for card in [".print tran v(out)", ".meas tran x max v(out)", ".step param x 1 2 1", ".title x", ".save all"] {
        assert!(refusal(card, Role::Models).contains("not a card"), "{card:?}");
    }
    assert!(refusal("r1 1 0 1k\n.end\nr2 1 0 1k", Role::Circuit).contains("line 2 of the text: .end"));
    for (card, option) in [(".options reltol=1e-3 autostop", "autostop"), (".option keepopinfo", "keepopinfo"), (".options method = gear x=1", "x")] {
        assert!(refusal(card, Role::Circuit).contains(&format!("the option {option:?}")), "{card:?}");
    }
    for card in [".options reltol=1e-3,autostop", ".options reltol=(1) (autostop)", ".options savecurrents,keepopinfo"] {
        assert!(refusal(card, Role::Circuit).contains("is not one that this adapter passes on"), "{card:?}");
    }
    // An option that takes no value leaves the next word to be an option of its own.
    for card in [".options klu=autostop", ".options reltol=", ".options reltol==1", ".options reltol=1;autostop", ".options temp='1'autostop"] {
        assert!(refusal(card, Role::Circuit).contains("is neither a number"), "{card:?}");
    }
}

#[test]
fn lists_the_signals_that_a_circuit_saves() -> Result<()> {
    let circuit = "r1 1 0 1k\n.save V(Out) i( V1 ),x1.n2\n+ v(a[3], b) @m1[gm]\n.param x=1\n.SAVE \"v(c)\" V1#branch v(v2#branch) all";
    let expected = ["v(out)", "i(v1)", "x1.n2", "v(a[3])", "v(b)", "@m1[gm]", "v(c)", "i(v1)", "i(v2)", "all"];
    assert_eq!(check(circuit.as_bytes(), Role::Circuit, "the text")?, expected);
    Ok(())
}

#[test]
fn collects_what_a_text_defines_at_its_top_level() -> Result<()> {
    let library = "\
.LIB tt
.param dvt=0 Mc_sw = 'a==b ? 1 : 2', w={x=3} l=(1)
+ late=2
.param f(x)='x*2' chosen=a>=b?1:2 last=1
.func g(a,b) {a+b}
.model Nch.1 nmos(level=1 vto=0.5)
.model nch.12 nmos
.model d.x d
.model .7 d
.if (dvt > 0)
.model either d
.else
.model or d
.endif
.subckt cell a b w=1u
.param inner=1
.model own r
.options gmin=1e-15
.ends cell
.temp 85
.options reltol=1e-4, METHOD=gear savecurrents
.global vpb! VSUBS
.endl tt
.lib ss
.model slow d
.endl
.model outside d
";
    check(library.as_bytes(), Role::Models, "the text")?;
    let found = definitions(library.as_bytes(), Some("TT"), &BTreeSet::new())?;
    let names = |kind: Kind| found.names.iter().filter(|(of, _)| *of == kind).map(|(_, name)| name.as_str()).collect::<Vec<_>>();
    assert_eq!(names(Kind::Parameter), ["chosen", "dvt", "f", "g", "l", "last", "late", "mc_sw", "w"]);
    assert_eq!(names(Kind::Model), [".7", "d.x", "either", "nch", "or"]);
    assert_eq!(names(Kind::Subcircuit), ["cell"]);
    assert_eq!(names(Kind::Option), ["method", "reltol", "savecurrents", "temp"]);
    assert_eq!(found.globals, ["vpb!".to_owned(), "vsubs".to_owned()].into());
    let slow = definitions(library.as_bytes(), Some("ss"), &BTreeSet::new())?;
    assert_eq!(slow.names, [(Kind::Model, "slow".to_owned())].into());
    let whole = definitions(b".model d1 d\n.subckt a b\n.ends\n.param x=1", None, &BTreeSet::new())?;
    assert_eq!(whole.names.len(), 3);
    Ok(())
}

/// Whether a line would do more than describe a circuit. This is written without the code under
/// test, and knows only what is dangerous.
fn dangerous(line: &str) -> bool {
    let line = line.trim_start().to_ascii_lowercase();
    let command = line.strip_prefix("*#").is_some_and(|rest| rest.contains(|c: char| c.is_ascii_alphanumeric()));
    let section = line.strip_prefix(".lib").is_some_and(|rest| rest.split_whitespace().count() > 1);
    command || section || line.starts_with('a') || line.starts_with(".control") || line.starts_with(".inc")
}

proptest! {
    /// However a reader ends its lines and joins its continuations, an accepted text gives it
    /// nothing dangerous.
    #[test]
    fn accepted_text_is_harmless_to_every_reader(pieces in prop::collection::vec(prop::sample::select(vec![
        "\n", "\n", "\n", "\n+", "\n+ ", "\r", "\r\n", "\x0b", "\x0c", " ", "\t", "*", "#", "*#", "\\", "\\\n", ".", "control", ".control", ".inc x",
        ".lib tt", ".lib a b", " b", "a1 1 2 m", "r1 1 0 1k", "r1 1 0 1k", ".param x=1", "shell",
    ]), 0..12)) {
        let text = pieces.concat();
        for role in [Role::Circuit, Role::Models] {
            if check(text.as_bytes(), role, "the text").is_err() {
                continue;
            }
            for line in text.split(['\n', '\r', '\x0b', '\x0c']) {
                prop_assert!(!dangerous(line), "{text:?} has {line:?}");
            }
            for joint in ["", " "] {
                for line in text.replace("\r\n", "\n").replace("\n+", joint).split('\n') {
                    prop_assert!(!dangerous(line), "{text:?} joins to {line:?}");
                }
            }
        }
    }
}

/// The fields of a line for a reader that knows some of the ways to write them. Text in quotes is
/// one field, and is marked.
fn fields(line: &str, separators: &[char], quotes: bool) -> Vec<(bool, String)> {
    let mut fields = Vec::new();
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        if separators.contains(&first) {
            rest = &rest[1..];
        } else if quotes && matches!(first, '"' | '\'') {
            let (field, tail) = rest[1..].split_once(first).unwrap_or((&rest[1..], ""));
            fields.push((true, field.to_ascii_lowercase()));
            rest = tail;
        } else {
            let end = rest.find(|c: char| separators.contains(&c) || quotes && matches!(c, '"' | '\'')).unwrap_or(rest.len());
            fields.push((false, rest[..end].to_ascii_lowercase()));
            rest = &rest[end..];
        }
    }
    fields
}

/// A line without the comment at its end.
fn uncommented(line: &str) -> &str {
    let ends = [line.find(';'), line.find("//"), line.find("$ "), line.ends_with('$').then(|| line.len() - 1)];
    &line[..ends.into_iter().flatten().min().unwrap_or(line.len())]
}

proptest! {
    /// Readers differ in what ends a field, in quotes and in comments at the end of a line. None of
    /// them finds a type of model, an option or a file in an accepted card that is not allowed.
    #[test]
    fn accepted_cards_mean_the_same_to_every_reader(
        head in prop::sample::select(vec![".model ", ".model ", ".options ", ".lib "]),
        pieces in prop::collection::vec(prop::sample::select(vec![
            "m", "tt", "nmos", "numd", "reltol", "klu", "autostop", "gear", "1", " ", " ", " ", ",", "=", "(", ")", "\"", "'", ";", "//", "$", "{", "}", "\n+",
        ]), 0..8),
    ) {
        let text = [head, &pieces.concat()].concat();
        if check(text.as_bytes(), Role::Models, "the text").is_ok() {
            let joined = text.replace("\n+", " ");
            let stripped = text.split("\n+").map(uncommented).collect::<Vec<_>>().join(" ");
            for card in [joined, stripped] {
                for separators in [&[' '][..], &[' ', '='], &[' ', ',', '=', '(', ')']] {
                    for quotes in [false, true] {
                        let fields = fields(&card, separators, quotes);
                        let harmful = match head {
                            ".model " => fields.get(2).is_some_and(|(_, kind)| kind.starts_with("numd")),
                            ".lib " => fields.len() > 2,
                            _ => fields.contains(&(false, "autostop".to_owned())),
                        };
                        prop_assert!(!harmful, "{text:?} reads as {fields:?}");
                    }
                }
            }
        }
    }
}
