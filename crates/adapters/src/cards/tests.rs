use proptest::prelude::*;

use super::*;

fn refusal(text: impl AsRef<[u8]>, role: Role) -> String {
    let text = text.as_ref();
    check(text, role, "the text").expect_err(&format!("{:?} must be refused", String::from_utf8_lossy(text))).to_string()
}

#[test]
fn accepts_a_testbench() -> Result<()> {
    let testbench = "* sources\nVdd vdd 0 1.8\nVin in 0 PULSE(0 1.8 0 10p\n+ 10p 1n 2n)\r\n\n  Cload out 0 {cl} ; the load\nB1 x 0 V=v(out)*2\n\
        E1 y 0 out 0 2\n.param cl=1f vt='26m*2'\n.options reltol=1e-4 METHOD = gear savecurrents\n.option temp=27\n.ic v(out)=0\n\
        .save v(out) i(Vdd) @m1[id]\n.temp 27\n.global vdd\n.func f(x) {x*2}\n*#### banner ####\n* note";
    // The banner has no letters after its *#.
    assert!(refusal(testbench, Role::Circuit).contains("line 17"), "a word after *# makes a command");
    assert_eq!(check(testbench.replace(" banner ", "").as_bytes(), Role::Circuit, "the testbench")?, [] as [&str; 0]);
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
    let cases: [(&str, &str); 27] = [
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
        (".param x=`calc`", "backquote"),
        (".csparam x=1", "not a card"),
        (".hdl x.va", "not a card"),
        ("r1 1 0 1k\\\n.model m d", "backslash"),
        ("+ .control", "none before it"),
        ("r1 1 0 1k\n\n+a1 1 2 m", "continues a blank line"),
        ("r1 1 0 1k\n*\n+#shell calc", "continues a blank line or a comment"),
        ("\"r1\" 1 0 1k", "not an element"),
        (".", "not a card"),
    ];
    for (text, expected) in cases {
        for role in [Role::Circuit, Role::Models] {
            let refusal = refusal(text, role);
            assert!(refusal.contains(expected), "{text:?}: {refusal}");
        }
    }
    for file in [".lib models.lib tt", ".lib \"a b\" tt"] {
        assert!(refusal(file, Role::Models).contains("reads another file"), "{file:?}");
    }
    assert!(refusal(".lib tt", Role::Circuit).contains("reads another file"));
    assert!(refusal(".save v(out) > /tmp/x", Role::Circuit).contains("only names of signals"));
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
