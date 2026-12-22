# SiliconCraft

**An open-source semiconductor design suite, from transistor to tapeout. Built in Rust.**

> **Status: engineering foundations.** The headless engine supports project creation, editing,
> undo, redo and saves. The CLI can create and inspect project folders and add libraries. See
> [CAPABILITIES.md](CAPABILITIES.md) for implemented features and [ARCHITECTURE.md](ARCHITECTURE.md)
> for planned work.

SiliconCraft aims to be a free, cross-platform EDA platform for designing, simulating, verifying and
laying out integrated circuits: schematic capture, physical layout, circuit simulation, DRC/LVS/PEX
and, later, digital implementation. Its first target is custom transistor-level design on open
process design kits (IHP SG13G2 first, then SKY130 and GF180MCU).

Like the Craft projects it builds on, it has one headless Rust engine that the desktop app, the
browser build, the command line and an MCP server all drive, so people and AI agents work on the same
design through the same commands and undo history.

## Built on the Tangency Labs Craft projects

SiliconCraft follows the architecture of, and reuses code from:

- [**PCBCraft**](https://github.com/tangency-labs/pcbcraft): open-source PCB design in Rust
  (MIT OR Apache-2.0). Workspace conventions, contributor rules and the units crate come from it.
- [**SolidCraft**](https://github.com/tangency-labs/solidcraft): parametric 3D CAD in Rust
  (MIT OR Apache-2.0). Its shared UI kit, viewport, MCP server and control channel crates are the
  planned basis for SiliconCraft's interfaces.
- [**solidcore**](https://github.com/tangency-labs/solidcore): the B-rep kernel behind SolidCraft
  (Apache-2.0), a candidate for 3D die and package views.

What came from where, at which revision, is recorded in [ATTRIBUTION.md](ATTRIBUTION.md).
SiliconCraft is an independent project and is not made or endorsed by Tangency Labs.

## Building

```sh
cargo test --workspace
```

Rust 1.95 or later.

## Creating and editing a project

```sh
cargo run -p siliconcraft-cli -- new ./amplifier --name "Amplifier"
cargo run -p siliconcraft-cli -- add-library ./amplifier analog
cargo run -p siliconcraft-cli -- info ./amplifier --json
```

`new` accepts a new or empty folder and defaults to its directory name. `add-library` saves an
empty library to an existing project. All three commands accept `--json`, which reports the
project name, design revision, technology lock and library names.

To create a project with an installed package and verify it again when reopening, pass the
package directory explicitly. `info` can display the recorded lock when the package is unavailable.

```sh
cargo run -p siliconcraft-cli -- new ./amplifier --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- info ./amplifier --pdk ./pdks/example/1.0.0 --json
```

[Installed package format](docs/pdk-package-format.md)

## Exporting a layout hierarchy

For an existing layout cell `Amp` in the `analog` library, export it and its reachable masters to a
new GDSII file with explicit layer mappings:

```sh
cargo run -p siliconcraft-cli -- export-gds ./amplifier Amp ./amplifier.gds \
  --library analog --layer-map 11=5/0 --json
```

The example maps native layer 11 to GDSII layer 5 and datatype 0. Repeat `--layer-map` for every
native layer used in the hierarchy. `--gds-library` sets the name written to the stream when the native
library name is unsuitable as a GDSII identifier. Use `--library=<name>` for native names that
start with `--`. The destination directory must support hard links so the CLI can publish the
completed file atomically.

## Importing a layout hierarchy

Import an existing GDSII file into a library in an existing project. Use the same layer mapping
syntax as export. Here, GDSII layer 5 and datatype 0 become native layer 11.

```sh
cargo run -p siliconcraft-cli -- import-gds ./amplifier ./reference.gds \
  --library analog --layer-map 11=5/0 --json
```

The import keeps the named structures and their placements as editable cells. The command saves
the entire import together and reports the resulting revision and cell IDs. Choose a destination
library with no conflicting cell names. The shared Rust session applies the import as one undoable
transaction.

## Checking design rules

Check a layout cell and its placed hierarchy against the project's installed package:

```sh
cargo run -p siliconcraft-cli -- drc ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --json
```

Width, spacing, enclosure, extension and area rules are checked. Density, antenna and other rules are not. [What
each kind of rule means](docs/pdk-package-format.md#what-each-rule-kind-means) is part of the package format. A rule on
two layers forbids them to overlap, or a shape of the inner layer to lie beside the outer one, unless the package says
that it is allowed. The report lists the checked rule IDs, what a rule leaves out because of such a permission, and the
declared rules it could not check, with the reason. Every violation has marker polygons in nanometres and, for a
distance, the measured value. A rule lists at most 10,000 markers, and the report names every rule that has more.

A pass covers the checked rules only and is not a manufacturing signoff. The results have not been compared
with a reference tool yet. The whole check stops with an error if a layer of a checked rule has a sloped edge
or an unsupported path, or has more than 2^24 placed outline corners (about four million rectangles). A width,
spacing, enclosure or extension rule also stops it above 2^20 rectangles after merging, counting both layers
of the rule, or if too many shapes lie within its limit of each other. An extension rule also stops it if its
layers cross more than about half a million times. Tens of thousands of wires side by side that all end at different
heights can take minutes, because merging a layer is slow for them.

The exit code is 0 when every checked rule passes, 2 when a rule is broken or no rule could be
checked, and 1 when the check could not run.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md).

## Licence

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in SiliconCraft by you, as defined in the Apache-2.0 licence, shall be dual licensed as
above, without any additional terms or conditions.

PDKs, device models and standard-cell libraries used with SiliconCraft keep their own licences.
