use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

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
