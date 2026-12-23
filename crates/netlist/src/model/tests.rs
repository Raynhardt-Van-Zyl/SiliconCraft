use super::*;

fn read(rest: &str) -> Result<Model> {
    Model::read(rest, Dialect::Ngspice)
}

#[track_caller]
fn refused(rest: &str, reason: &str) {
    let refusal = read(rest).expect_err(rest).to_string();
    assert!(refusal.contains(reason), "{rest:?} gave {refusal}");
}

#[test]
fn a_model_has_a_name_a_kind_and_parameters_in_order() -> Result<()> {
    let parameters = [("LEVEL", "54"), ("version", "4.8.2"), ("vth0", "{0.4 + dv}"), ("mfg", "abc")];
    let expected =
        Model { name: "nch.1".into(), kind: "NMOS".into(), parameters: parameters.map(|(name, value)| (name.to_owned(), value.to_owned())).to_vec() };
    for rest in [
        "nch.1 NMOS LEVEL=54 version=4.8.2 vth0={0.4 + dv} mfg=abc",
        "nch.1 NMOS (LEVEL = 54 version=4.8.2 vth0={0.4 + dv} mfg=abc)",
        "nch.1 NMOS( LEVEL=54, version=4.8.2,vth0={0.4 + dv} , mfg=abc )",
    ] {
        assert_eq!(read(rest)?, expected, "{rest}");
    }
    let bare = Model { name: "1N4148".into(), kind: "d".into(), parameters: Vec::new() };
    assert_eq!((read("1N4148 d")?, read("1N4148 d()")?), (bare.clone(), bare));
    Ok(())
}

/// A code model or a numerical model is a program or writes files, and other kinds are unknown.
#[test]
fn only_kinds_that_describe_a_device_are_read() {
    for kind in KINDS {
        assert!(read(&format!("m {}", kind.to_uppercase())).is_ok(), "{kind}");
        let is_spice3 = !matches!(kind, "l" | "res" | "vdmos");
        assert_eq!(Model::read(&format!("m {kind}"), Dialect::Spice3).is_ok(), is_spice3, "{kind}");
    }
    for kind in ["d_process", "file_source", "xfer", "numd", "nbjt", "numos", "bsimcmg", "ekv_va", "state"] {
        refused(&format!("m {kind} file=x"), &format!("\"{kind}\", the kind of the model \"m\", is not a kind that is read"));
    }
}

#[test]
fn a_model_card_that_does_not_fit_is_refused() {
    for (rest, reason) in [
        ("", "has no name"),
        ("nch", "the model \"nch\" has no kind"),
        ("5 nmos", "the number \"5\" stands where a model name belongs"),
        ("off nmos", "the OFF flag"),
        ("nch nmos (vto=1", "the parenthesis of the model \"nch\" is not closed"),
        ("nch nmos vto=1)", "\")\" stands where a name belongs"),
        ("nch nmos (vto=1) kp=2", "\"kp\" is left over"),
        ("nch nmos (vto=1,,kp=2)", "\",\" stands where a name belongs"),
        ("nch nmos (vto=1,)", "\")\" stands where a name belongs"),
        ("nch nmos (,vto=1)", "\",\" stands where a name belongs"),
        ("nch nmos (vto)", "\"vto\" stands where a parameter=value of the model \"nch\" belongs"),
        ("nch nmos vto 1", "\"vto\" stands where a parameter=value"),
        ("nch nmos vto=", "the parameter \"vto\" of the model \"nch\" has no value"),
        ("nch nmos vto==1", "has no value"),
        ("nch nmos vto=(1)", "has no value"),
        ("nch nmos vto=1 VTO=2", "the parameter \"VTO\" of the model \"nch\" is given twice"),
        ("nch nmos 2x=1", "\"2x\" stands where a parameter=value"),
        ("nch nmos tox=2*(1+3)", "\"(\" stands where a name belongs"),
        ("nch nmos file=\"a b\"", "neither a name nor a value"),
        ("nch ako: other nmos", "neither a name nor a value"),
    ] {
        refused(rest, reason);
    }
}

#[test]
fn a_bin_is_a_number_after_the_last_point() {
    for (name, base) in
        [("nch.1", Some("nch")), ("a.b.12", Some("a.b")), ("nch", None), ("nch.", None), (".1", None), ("nch.1a", None), ("nch.x.", None)]
    {
        assert_eq!(bin_of(name), base, "{name}");
    }
}
