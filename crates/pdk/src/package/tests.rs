use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::{Corner, DeviceDef, DeviceKind, SizeLimits};

const LAYERS: &str = r#"
[[layers]]
id = 17
name = "metal1"
gds_layer = 71
gds_datatype = 20
purpose = "drawing"
conducting = true

[[layers]]
id = 3
name = "metal1_pin"
gds_layer = 71
gds_datatype = 21
purpose = "pin"
conducting = true
"#;

const VIA_LAYERS: &str = r#"
[[layers]]
id = 29
name = "metal2"
gds_layer = 22
gds_datatype = 0
purpose = "drawing"
conducting = true

[[layers]]
id = 45
name = "via12"
gds_layer = 23
gds_datatype = 0
purpose = "drawing"
conducting = false
"#;

const NATIVE_RULES: &str = r#"
[[rules]]
id = "M1.width"
kind = "min_width"
layer = 17
width_nm = 30

[[rules]]
id = "M1.M2.spacing"
kind = "min_spacing"
layer = 17
other = 29
spacing_nm = 15

[[rules]]
id = "V1.enclosure"
kind = "min_enclosure"
inner = 45
outer = 29
enclosure_nm = 5

[[rules]]
id = "antenna"
kind = "unsupported"
description = "Describe the antenna rule for future verification"
"#;

const VIAS: &str = r#"
[[vias]]
name = "via12_small"
bottom = 17
cut = 45
top = 29
cut_size_nm = 10
cut_spacing_nm = 5

[[vias]]
name = "via12_wide"
bottom = 17
cut = 45
top = 29
cut_size_nm = 20
cut_spacing_nm = 10
"#;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("siliconcraft-pdk-package-{}-{serial}", std::process::id()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn manifest(name: &str, version: &str) -> String {
    format!("schema = 1\nname = {name:?}\nversion = {version:?}\nprocess = \"Synthetic test process\"\ngrid_nm = 5\n")
}

fn write_release(dir: &Path, name: &str, version: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir.join("models"))?;
    fs::write(dir.join("pdk.toml"), manifest(name, version))?;
    fs::write(dir.join("layers.toml"), LAYERS)?;
    fs::write(dir.join("models/models.spice"), b"synthetic-model-v1\n")
}

#[test]
fn installed_technology_preserves_authored_layers_and_resolves_their_mappings() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "v1")?;
    let technology = load(&scratch.0)?;
    assert_eq!(technology.name, "example");
    assert_eq!(technology.process, "Synthetic test process");
    assert_eq!(technology.grid, 5);
    assert_eq!(technology.qualification, Qualification::Experimental);
    assert_eq!(technology.layers.iter().map(|layer| layer.id).collect::<Vec<_>>(), [LayerId(17), LayerId(3)]);
    assert_eq!(technology.layer("metal1")?, &technology.layers[0]);
    assert_eq!(technology.layer_by_gds(GdsLayer { layer: 71, datatype: 21 })?.purpose, LayerPurpose::Pin);
    assert!(matches!(technology.layer("metal2"), Err(Refusal::Invalid { .. })));
    assert!(matches!(technology.layer_by_gds(GdsLayer { layer: 0, datatype: 0 }), Err(Refusal::Invalid { .. })));
    assert_eq!(technology.lock.name, technology.name);
    assert_eq!(technology.lock.version, "v1");
    assert_eq!(technology.lock.sha256.len(), 64);
    assert!(verify(&technology.lock, &scratch.0)?);
    Ok(())
}

#[test]
fn lock_binds_relative_names_metadata_and_model_bytes() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let source = scratch.0.join("source");
    let copy = scratch.0.join("relocated");
    write_release(&source, "example", "1")?;
    write_release(&copy, "example", "1")?;
    let lock = load(&source)?.lock;
    assert_eq!(load(&copy)?.lock, lock);
    assert!(verify(&lock, &copy)?);
    let model = copy.join("models/models.spice");
    fs::write(&model, b"synthetic-model-v2\n")?;
    assert!(!verify(&lock, &copy)?);
    fs::write(&model, b"synthetic-model-v1\n")?;
    fs::rename(&model, copy.join("models/renamed.spice"))?;
    assert!(!verify(&lock, &copy)?);
    fs::rename(copy.join("models/renamed.spice"), &model)?;
    let wrong_identity = PdkLock { version: "2".into(), ..lock.clone() };
    assert!(!verify(&wrong_identity, &copy)?);
    fs::remove_file(copy.join("layers.toml"))?;
    assert!(!verify(&lock, &copy)?);
    assert!(load(&copy).is_err());
    Ok(())
}

#[test]
fn a_lock_is_the_same_package_with_its_digest_in_any_case_and_nothing_else_different() {
    let lock = PdkLock { name: "example".into(), version: "1a".into(), sha256: "ab".repeat(32) };
    assert!(lock.is_same_package(&lock) && lock.is_same_package(&PdkLock { sha256: "Ab".repeat(32), ..lock.clone() }));
    for other in [
        PdkLock { name: "Example".into(), ..lock.clone() },
        PdkLock { version: "1A".into(), ..lock.clone() },
        PdkLock { sha256: "ac".repeat(32), ..lock.clone() },
        PdkLock { sha256: "ab".repeat(31), ..lock.clone() },
    ] {
        assert!(!lock.is_same_package(&other) && !other.is_same_package(&lock), "{other:?}");
    }
}

#[test]
fn a_purpose_has_the_name_that_the_layer_file_uses() -> std::result::Result<(), Box<dyn std::error::Error>> {
    use LayerPurpose::{Blockage, Drawing, Fill, Label, Marker, Pin};
    for purpose in [Drawing, Pin, Label, Blockage, Fill, Marker] {
        let read: std::collections::BTreeMap<String, LayerPurpose> = toml::from_str(&format!("purpose = {:?}", purpose.name()))?;
        assert_eq!(read["purpose"], purpose);
    }
    Ok(())
}

#[test]
fn a_file_is_identified_only_while_the_package_matches_its_lock() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "1")?;
    let model = scratch.0.join("models/models.spice");
    // The SHA-256 of "abc" from FIPS 180-4.
    fs::write(&model, b"abc")?;
    let lock = load(&scratch.0)?.lock;
    let found = locked_file(&lock, &scratch.0, "models/models.spice")?;
    assert_eq!(fs::canonicalize(&found.path)?, fs::canonicalize(&model)?);
    assert_eq!(found.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    for other in ["models.spice", "models", "MODELS/models.spice", "../models.spice", "pdk.toml", ""] {
        let refused = locked_file(&lock, &scratch.0, other);
        assert!(matches!(&refused, Err(Refusal::Invalid { reason, .. }) if reason.contains("has no model file")), "{other}: {refused:?}");
    }
    let renamed = PdkLock { version: "2".into(), ..lock.clone() };
    for wrong in [renamed, PdkLock { name: "other".into(), ..lock.clone() }, PdkLock { sha256: "0".repeat(64), ..lock.clone() }] {
        let refused = locked_file(&wrong, &scratch.0, "models/models.spice");
        assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("no longer holds")), "{refused:?}");
    }
    // Another file of the package counts as well.
    fs::write(scratch.0.join("notes.txt"), b"new")?;
    assert!(matches!(locked_file(&lock, &scratch.0, "models/models.spice"), Err(Refusal::Conflict { .. })));
    Ok(())
}

#[test]
fn package_manifest_refuses_unsupported_schema_and_inconsistent_metadata() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "1")?;
    let metadata = scratch.0.join("pdk.toml");
    let valid = manifest("example", "1");
    fs::write(&metadata, valid.replace("schema = 1", "schema = 2"))?;
    assert!(matches!(load(&scratch.0), Err(Refusal::Unsupported { .. })));
    for (text, diagnostic) in [
        (valid.replace("grid_nm = 5", "grid_nm = 0"), "grid_nm"),
        (valid.replace("Synthetic test process", " "), "process must be nonempty"),
        (manifest("../other", "1"), "one directory name"),
        (format!("{valid}qualification = \"production\"\n"), "qualification"),
    ] {
        fs::write(&metadata, text)?;
        assert!(matches!(load(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains(diagnostic)));
    }
    Ok(())
}

#[test]
fn layer_mapping_rejects_duplicate_keys_and_malformed_schema() {
    for (text, diagnostic) in [
        (LAYERS.replace("id = 3", "id = 17"), "duplicate native layer id"),
        (LAYERS.replace("metal1_pin", "metal1"), "duplicate layer name"),
        (LAYERS.replace("gds_datatype = 21", "gds_datatype = 20"), "duplicate GDS mapping 71/20"),
        (LAYERS.replace("metal1_pin", " "), "invalid layer name"),
        (LAYERS.replace("purpose = \"pin\"", "purpose = \"unknown\""), "unknown"),
        ("layers = []".into(), "at least one layer"),
    ] {
        assert!(matches!(read_layer_map(&text), Err(Refusal::Invalid { reason, .. }) if reason.contains(diagnostic)), "{diagnostic}");
    }
}

#[test]
fn installed_packages_follow_name_version_directories() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0.join("zeta/1"), "zeta", "1")?;
    write_release(&scratch.0.join("alpha/2"), "alpha", "2")?;
    write_release(&scratch.0.join("alpha/1"), "alpha", "1")?;
    fs::create_dir_all(scratch.0.join("cache/download"))?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStringExt;
        fs::create_dir(scratch.0.join(OsString::from_vec(vec![0xff])))?;
    }
    let releases = list_installed(&scratch.0)?;
    assert_eq!(
        releases.iter().map(|lock| (lock.name.as_str(), lock.version.as_str())).collect::<Vec<_>>(),
        [("alpha", "1"), ("alpha", "2"), ("zeta", "1")]
    );
    for release in releases {
        assert!(verify(&release, &scratch.0.join(&release.name).join(&release.version))?);
    }
    write_release(&scratch.0.join("zeta/misnamed"), "zeta", "4")?;
    assert!(matches!(list_installed(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains("misnamed") && reason.contains("zeta/4")));
    Ok(())
}

#[test]
fn load_verifies_and_resolves_declared_rules_and_vias() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "1")?;
    let metadata = manifest("example", "1");
    fs::write(scratch.0.join("pdk.toml"), format!("{metadata}rules_file = 'rules.toml'\nvias_file = 'vias.toml'\n"))?;
    fs::write(scratch.0.join("layers.toml"), format!("{LAYERS}{VIA_LAYERS}"))?;
    fs::write(scratch.0.join("rules.toml"), NATIVE_RULES)?;
    fs::write(scratch.0.join("vias.toml"), VIAS)?;
    let technology = load(&scratch.0)?;
    assert_eq!(technology.rules, crate::read_rules(NATIVE_RULES)?);
    assert_eq!(technology.rules_for(LayerId(17))?.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), ["M1.width", "M1.M2.spacing"]);
    assert_eq!(technology.rules_for(LayerId(29))?.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), ["M1.M2.spacing", "V1.enclosure"]);
    assert_eq!(technology.rules_for(LayerId(45))?.len(), 1);
    assert_eq!(
        technology.via_between(LayerId(17), LayerId(29))?.iter().map(|via| via.name.as_str()).collect::<Vec<_>>(),
        ["via12_small", "via12_wide"]
    );
    assert!(technology.via_between(LayerId(29), LayerId(17))?.is_empty());
    assert!(matches!(technology.rules_for(LayerId(999)), Err(Refusal::Invalid { .. })));
    assert!(matches!(technology.via_between(LayerId(17), LayerId(999)), Err(Refusal::Invalid { .. })));
    assert!(verify(&technology.lock, &scratch.0)?);

    fs::write(scratch.0.join("rules.toml"), NATIVE_RULES.replace("width_nm = 30", "width_nm = 40"))?;
    assert!(!verify(&technology.lock, &scratch.0)?);
    fs::write(scratch.0.join("rules.toml"), NATIVE_RULES.replace("other = 29", "other = 999"))?;
    assert!(matches!(load(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains("999")));
    fs::write(scratch.0.join("rules.toml"), NATIVE_RULES)?;
    fs::write(scratch.0.join("vias.toml"), VIAS.replace("cut = 45", "cut = 999"))?;
    assert!(matches!(load(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains("999")));
    Ok(())
}

#[test]
fn declarations_require_manifest_opt_in_and_named_package_files() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "1")?;
    let unrelated = scratch.0.join("rules.toml");
    fs::write(&unrelated, b"opaque companion metadata")?;
    let technology = load(&scratch.0)?;
    assert!(technology.rules.is_empty());
    assert!(technology.vias.is_empty());
    fs::write(&unrelated, b"modified opaque metadata")?;
    assert!(!verify(&technology.lock, &scratch.0)?);

    let metadata = manifest("example", "1");
    fs::write(scratch.0.join("pdk.toml"), format!("{metadata}rules_file = '../rules.toml'\n"))?;
    assert!(matches!(load(&scratch.0), Err(Refusal::Unsupported { reason, .. }) if reason.contains("rules_file")));
    fs::write(scratch.0.join("pdk.toml"), format!("{metadata}vias_file = 'vias.toml'\n"))?;
    assert!(matches!(load(&scratch.0), Err(Refusal::Invalid { reason, .. }) if reason.contains("vias.toml")));
    Ok(())
}

#[test]
fn verification_hashes_declared_files_without_interpreting_them() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_release(&scratch.0, "example", "1")?;
    let root = &scratch.0;
    let metadata = manifest("example", "1");
    fs::write(root.join("pdk.toml"), format!("{metadata}rules_file = 'rules.toml'\nvias_file = 'vias.toml'\n"))?;
    fs::write(root.join("rules.toml"), b"\xff")?;
    fs::write(root.join("vias.toml"), b"\xff")?;
    let mut lock = PdkLock { name: "example".to_owned(), version: "1".to_owned(), sha256: read_package(root)?.sha256 };
    assert!(verify(&lock, root)?);
    assert!(matches!(load(root), Err(Refusal::Invalid { reason, .. }) if reason.contains("rules.toml")));

    // A missing layer map contributes no file bytes and is allowed during verification.
    fs::remove_file(root.join("layers.toml"))?;
    assert!(!verify(&lock, root)?);
    lock.sha256 = read_package(root)?.sha256;
    assert!(verify(&lock, root)?);
    fs::create_dir(root.join("layers.toml"))?;
    assert!(matches!(verify(&lock, root), Err(Refusal::Invalid { reason, .. }) if reason.contains("layers.toml")));
    Ok(())
}

/// Fenced blocks of the package format page that start with a comment naming their file.
fn documented_files() -> Vec<(&'static str, &'static str)> {
    let mut files = Vec::new();
    for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
        for block in include_str!("../../../../docs/pdk-package-format.md").split(fence).skip(1) {
            let text = block.split("```").next().unwrap();
            files.push((text.lines().next().unwrap().strip_prefix(comment).unwrap(), text));
        }
    }
    files
}

fn write_documented(dir: &Path) -> std::io::Result<()> {
    fs::create_dir(dir.join("models"))?;
    documented_files().into_iter().try_for_each(|(name, text)| fs::write(dir.join(name), text))
}

#[test]
fn the_documented_package_loads_with_its_devices_and_corners() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    write_documented(&scratch.0)?;
    let names: Vec<_> = documented_files().iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["pdk.toml", "layers.toml", "rules.toml", "vias.toml", "devices.toml", "corners.toml", "parasitics.toml", "models/core.lib"]);
    let technology = load(&scratch.0)?;
    assert!(verify(&technology.lock, &scratch.0)?);

    let names: Vec<_> = technology.devices.iter().map(|device| device.name.as_str()).collect();
    assert_eq!(names, ["nmos_core", "pmos_low_vt", "pmos_core", "gate_resistor"]);
    let needs = |device: &DeviceDef| device.parameters.iter().filter(|name| device.requires(name)).cloned().collect::<Vec<_>>();
    assert!(technology.devices.iter().all(|device| needs(device) == ["w", "l"]), "only the list and m make the difference");
    let optional: Vec<_> = technology.devices.iter().map(|device| device.optional_parameters.len()).collect();
    assert_eq!(optional, [0, 0, 2, 0]);
    let nmos = technology.device("nmos_core")?;
    let layout = nmos.mos_layout()?;
    assert_eq!(nmos, &technology.devices[0]);
    assert_eq!(technology.via(&layout.source_drain_via)?.bottom, layout.active);
    assert_eq!(technology.via(&layout.gate_via)?.bottom, layout.gate);
    assert_eq!(layout.width, SizeLimits { min: 200, max: Some(10_000) });
    assert_eq!(technology.device("pmos_low_vt")?.mos_layout()?.markers, [technology.layer("low_vt")?.id]);
    assert!(matches!(technology.device("gate_resistor")?.mos_layout(), Err(Refusal::Unsupported { reason, .. }) if reason.contains("gate_resistor")));
    for name in ["NMOS_CORE", "nmos", ""] {
        assert!(matches!(technology.device(name), Err(Refusal::Invalid { reason, .. }) if reason.contains(&format!("unknown device {name:?}"))));
    }
    assert!(matches!(technology.via("contact"), Err(Refusal::Invalid { reason, .. }) if reason.contains("unknown via \"contact\"")));
    assert_eq!(technology.devices_of_kind(DeviceKind::Pmos), [&technology.devices[1], &technology.devices[2]]);
    assert!(technology.devices_of_kind(DeviceKind::Npn).is_empty());

    let linked: Vec<_> = technology.layers.iter().filter_map(|layer| Some((layer.name.as_str(), layer.id.0, layer.conductor?))).collect();
    let metal = technology.layer("metal1")?.id;
    assert_eq!(linked, [("metal1_pin", 14, metal), ("metal1_label", 15, metal)]);

    let corner = |name: &str, section: &str| Corner { name: name.into(), model_library: "models/core.lib".into(), section: section.into() };
    assert_eq!(technology.corners, [corner("typical", "tt"), corner("slow", "ss")]);

    let parasitics = technology.parasitics.as_ref().ok_or("no parasitics")?;
    assert_eq!(parasitics.source, "Made-up round values for a made-up process");
    let values: Vec<_> = parasitics.capacitances.iter().map(|wire| (wire.layer.0, wire.area.to_string(), wire.edge.to_string())).collect();
    let expected = [(2, "100", "50"), (11, "40", "40"), (13, "20", "30")];
    assert_eq!(values, expected.map(|(layer, area, edge)| (layer, area.to_owned(), edge.to_owned())));
    Ok(())
}

#[test]
fn load_reports_the_declaration_file_that_breaks_a_reference() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let root = &scratch.0;
    write_documented(root)?;
    let lock = load(root)?.lock;
    for (file, old, new, diagnostic) in [
        ("devices.toml", "gate = 2", "gate = 99", "devices.toml: device \"nmos_core\" layout: gate refers to unknown layer ID 99"),
        ("devices.toml", "\"gate_contact\"", "\"none\"", "devices.toml: device \"nmos_core\" layout: gate_via refers to unknown via \"none\""),
        ("vias.toml", "name = \"gate_contact\"", "name = \"renamed\"", "gate_via refers to unknown via \"gate_contact\""),
        ("pdk.toml", "vias_file = \"vias.toml\"\n", "", "source_drain_via refers to unknown via \"active_contact\""),
        ("pdk.toml", "grid_nm = 5", "grid_nm = 7", "min_width_nm must be a multiple of the 7 nm manufacturing grid"),
        ("corners.toml", "models/core.lib", "models/none.lib", "corners.toml: corner \"typical\" has model_library \"models/none.lib\""),
        ("parasitics.toml", "layer = 13", "layer = 1", "parasitics.toml: layer \"active\" (ID 1) is the active of device \"nmos_core\""),
    ] {
        let path = root.join(file);
        let original = fs::read_to_string(&path)?;
        fs::write(&path, original.replace(old, new))?;
        let result = load(root);
        assert!(matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains(diagnostic)), "{diagnostic}: {result:?}");
        assert!(!verify(&lock, root)?);
        fs::write(&path, original)?;
    }
    assert_eq!(load(root)?.lock, lock);

    for file in ["devices.toml", "corners.toml", "parasitics.toml"] {
        let original = fs::read(root.join(file))?;
        fs::write(root.join(file), b"\xff")?;
        assert!(matches!(load(root), Err(Refusal::Invalid { reason, .. }) if reason.starts_with(file)));
        fs::remove_file(root.join(file))?;
        assert!(matches!(load(root), Err(Refusal::Invalid { reason, .. }) if reason.contains(&format!("declares {file} but the file is missing"))));
        fs::write(root.join(file), original)?;
    }
    fs::remove_file(root.join("models/core.lib"))?;
    assert!(matches!(load(root), Err(Refusal::Invalid { reason, .. }) if reason.contains("corners.toml") && reason.contains("models/core.lib")));
    Ok(())
}

/// The vias are only known to `load`, so it checks the conductors again with them.
#[test]
fn load_refuses_a_conductor_that_is_or_names_a_cut_layer() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let root = &scratch.0;
    write_documented(root)?;
    let (layers, vias) = (fs::read_to_string(root.join("layers.toml"))?, fs::read_to_string(root.join("vias.toml"))?);
    assert_eq!((vias.matches("cut = 12").count(), layers.matches("name = \"via1\"").count()), (1, 1));
    fs::write(root.join("vias.toml"), vias.replace("cut = 12", "cut = 15"))?;
    let refused = |reason: &str| Err(Refusal::invalid("pdk::load", reason));
    assert_eq!(load(root), refused("layer \"metal1_label\" (ID 15) has conductor 11, but a via has its cuts on \"metal1_label\""));

    fs::write(root.join("vias.toml"), vias)?;
    let conducting = layers.replace(
        "gds_layer = 12\ngds_datatype = 0\npurpose = \"drawing\"\nconducting = false",
        "gds_layer = 12\ngds_datatype = 0\npurpose = \"drawing\"\nconducting = true",
    );
    assert_ne!(conducting, layers);
    fs::write(root.join("layers.toml"), &conducting)?;
    load(root)?;
    fs::write(root.join("layers.toml"), conducting.replacen("conductor = 11", "conductor = 12", 1))?;
    assert_eq!(load(root), refused("layer \"metal1_pin\" (ID 14) has conductor 12, but a via has its cuts on \"via1\""));
    // A layer map by itself knows no vias.
    assert!(read_layer_map(&fs::read_to_string(root.join("layers.toml"))?).is_ok());
    Ok(())
}

/// A package from before the field loads as it did, without conductors.
#[test]
fn a_package_that_does_not_use_the_field_names_no_conductor() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let layers = read_layer_map(&format!("{LAYERS}{VIA_LAYERS}"))?;
    assert_eq!(layers.iter().map(|layer| (layer.id.0, layer.conductor)).collect::<Vec<_>>(), [(17, None), (3, None), (29, None), (45, None)]);
    Ok(())
}

#[test]
fn packages_without_the_newer_settings_keep_their_fingerprint() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let scratch = Scratch::new()?;
    let root = &scratch.0;
    write_release(root, "example", "1")?;
    for file in ["devices.toml", "corners.toml"] {
        fs::write(root.join(file), b"opaque companion \xff")?;
    }
    let technology = load(root)?;
    assert!(technology.devices.is_empty() && technology.corners.is_empty() && technology.parasitics.is_none());
    // Computed outside this crate from the framing in the package format page.
    assert_eq!(technology.lock.sha256, "1e056d99f2f3b6bfba7106d8cf28b8bf384d38cfaf4353d62631a511e9174ba4");
    for (setting, file) in [("devices_file", "../devices.toml"), ("corners_file", "corner.toml"), ("parasitics_file", "Parasitics.toml")] {
        fs::write(root.join("pdk.toml"), format!("{}{setting} = {file:?}\n", manifest("example", "1")))?;
        assert!(matches!(load(root), Err(Refusal::Unsupported { reason, .. }) if reason.contains(setting)));
    }
    Ok(())
}
