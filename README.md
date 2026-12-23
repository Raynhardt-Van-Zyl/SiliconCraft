# SiliconCraft

**An open-source semiconductor design suite, from transistor to tapeout. Built in Rust.**

> **Status: engineering foundations.** The headless engine supports project creation, editing,
> undo, redo and saves. The CLI can create and inspect project folders and add libraries, and an AI
> agent can work on a layout over MCP. See [CAPABILITIES.md](CAPABILITIES.md) for implemented features
> and [ARCHITECTURE.md](ARCHITECTURE.md) for planned work.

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
  (MIT OR Apache-2.0). The MCP protocol code comes from it, and its shared UI kit and viewport crates
  are the planned basis for SiliconCraft's interfaces.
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
native layer used in the hierarchy. A label's text type is the mapped datatype. `--gds-library` sets
the name written to the stream when the native library name has spaces or other characters that GDSII
names cannot have. Use `--library=<name>` for native names that start with `--`. The destination
directory must support hard links so the CLI can publish the completed file atomically.

`--gds-limits` selects what the receiving tool can read:

| Value | Layers and datatypes | Names | Points per shape |
| --- | --- | --- | --- |
| `release-6` | 0 to 63 | 32 letters, digits and `_`, also `$` and `?` for cells | 200 |
| `current` (default) | 0 to 65535 | printable ASCII without spaces | 200 |
| `long-records` | 0 to 65535 | printable ASCII without spaces | 8191 |

The points of a polygon include the closing one. A design that does not fit is refused, and nothing is
written.

## Importing a layout hierarchy

Import an existing GDSII file into a library in an existing project. Use the same layer mapping
syntax as export. Here, GDSII layer 5 and datatype 0 become native layer 11.

```sh
cargo run -p siliconcraft-cli -- import-gds ./amplifier ./reference.gds \
  --library analog --layer-map 11=5/0 --json
```

The import keeps the named structures and their placements as editable cells, with polygons at any
angle, wires and labels. The command saves the entire import together and reports the resulting
revision and cell IDs. Choose a destination library with no conflicting cell names. The shared Rust
session applies the import as one undoable transaction.

Some records have no place in a native design, such as the font and size of a label or the properties
of a shape. The command lists each kind that it did not keep, how often it occurs and where the first
one is. With `--json` they are in `not_kept`, and changes such as a converted database unit are in
`warnings`. Each member is only present when there is something to report. The library name and the
dates that every file has are not kept, and are not in the list. A file with geometry that cannot be
kept exactly is refused, with the byte offset of the reason.

## Checking design rules

Check a layout cell and its placed hierarchy against the project's installed package:

```sh
cargo run -p siliconcraft-cli -- drc ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --json
```

Only `min_area` rules are checked today. The report lists the checked rule IDs, the declared rules it
could not check, and marker polygons in nanometres for every undersized island. A pass covers the
checked rules only and is not a manufacturing signoff. Unsupported geometry on a checked layer, or
more than 2^24 placed outline corners (about four million rectangles), stops the check with an error.

The exit code is 0 when every checked rule passes, 2 when a rule is broken or no rule could be
checked, and 1 when the check could not run.

## Finding nets, shorts and opens

List which drawn conductors of a layout cell connect, through the cells placed in it as well:

```sh
cargo run -p siliconcraft-cli -- nets ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0
```

The package's conducting layers and vias decide what connects. Each of the cell's own labels names the
net of the conductor under it, which must be on the label's layer. Names are compared exactly. The
command reports:

- a short, which is a net with several names, with the shortest chain of shapes between its first name
  and the nearest other one;
- an open, which is a name on several nets, with the number of pieces and a label on each;
- loose ends: labels on no net, cuts that join nothing or leave a conductor they cover apart, and
  rectangles without width or height.

A shape inside a placed cell is named by the instances on the way down, such as
`X1/bars[2,0]/shape 17 of cell "LEAF" on metal1`, with the column and row of an array element. The
library is added when it is not the listed cell's.

This is not LVS, which has [a command of its own](#comparing-a-layout-with-a-netlist). It follows
conductors and knows no devices: diffusion stays connected under a gate, so a chain of shapes through a
transistor counts as a short. A cell that places this one can still connect the pieces of an open. Labels
inside placed cells name no net, so run the command on those cells too.

The exit code is 0 when nothing was found, 2 when there is a short, an open or a loose end, and 1 when
the command could not run. It is also 2 when labels name a net in fewer than two places, because no
short or open could have shown. A short needs two different names and an open needs one name in two
places, so a cell with one label on each net can exit with 0 although no open could have shown. The
report says which of the two it checked, and for how many names. Geometry on a conducting or cut layer
that is not Manhattan stops the command with an error that names the shape. So does a cell that places
more than 2^21 rectangles and labels, with an error that gives their number.

The text lists up to 20 entries of each kind, and only counts the nets without a name. Of a chain or an
instance path with more than 11 parts it shows the first and last five. `--json` lists every net with its
shape count and first shape, whole chains and paths, and every finding. It stops after 64 MiB of entries.
`left_out` then counts the missing entries of each kind, and is empty when the report is complete.

The shared Rust session returns the same nets for a design that is not saved yet. It can look up the net
at a point or of a placed shape, and the rectangles or merged geometry of a net on each layer.

## Comparing a layout with a netlist

Find the MOS transistors of a layout cell and the cells placed in it, and compare them and their nets with a
subcircuit of an ngspice netlist file (layout versus schematic):

```sh
cargo run -p siliconcraft-cli -- lvs ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --netlist ./amp.cir --top amp
```

The package's devices say which layers make a transistor. Its channel has to be a rectangle with diffusion
along two opposite sides, under exactly the implants, wells and markers of one device. The net of its bulk
comes from the taps in its well or in the substrate. The cell's own labels name the nets, without regard to
case. The ports are those of the layout view, or every labelled net if it has none.

Everything that this leaves open is a finding with its place and reason, such as a bent gate, a layer that
covers half a transistor, a transistor in a well without a tap, or one name on two nets. While there is a
finding the result is incomplete and never a match. The report then shows how the rest compares, which proves
nothing.

Each finger is one transistor. If the schematic has one transistor for all fingers, `--merge multipliers`
combines equal ones for `m=2`, and `--merge widths` adds up their widths. Only `w` and `l` are compared, and a
schematic that sets another parameter, such as `nf`, mismatches.

The report lists what the verdict depends on, such as merges, default parameters, the ports and the net of the
substrate. It also lists what it does not cover: declared devices that cannot be recognised, models that several
devices share, layers that took no part, and wells with neither a transistor nor a tap. Differences come with
the channels of the layout transistors they are about, or of the first one after a merge. The text has up to 20
entries of each kind and `--json` up to 64 MiB of them. The first line of the netlist is its title and is shown,
because a device on that line is not read.

The exit code is 0 only for a match. It is 2 when the two differ, when the comparison is undecided or when the
layout is not understood, and 1 when the command could not run, as for a netlist with a `.model` card or one of
more than 16 MiB.

Resistors, capacitors, diodes and bipolar devices are not recognised, and a drawn resistor counts as a wire. A
gate that does not reach beyond the active still counts as a transistor, so run `drc` as well. The results have
not been compared with a reference LVS tool, and a match is not a sign-off result.

## Editing shapes

List a layout cell's shapes with their IDs, check them against the manufacturing grid of the project's
installed package, and snap them to it:

```sh
cargo run -p siliconcraft-cli -- shapes ./amplifier Amp --library analog
cargo run -p siliconcraft-cli -- off-grid ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- snap ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --shape 42
```

`shapes` prints each shape's ID, layer, kind and bounds in nanometres. `--layer` limits it to one native
layer. `snap` moves the shapes given with `--shape`, or without it every shape that `off-grid` reports,
and saves the project. Snapped shapes keep their ID, layer and net. If one of them cannot be snapped,
the command names it and changes nothing.

These commands cover the cell's own shapes. Run them on the cells placed in it too: the shapes and
positions of placed cells are not checked, and neither are labels. `off-grid` exits with 0 when no
shape is off the grid, 2 when one is, and 1 when the check could not run. A path whose outline is
unsupported, for example one with round ends, can stop `off-grid` and a `snap` without `--shape`. The
error names it, and the other shapes can still be snapped with `--shape`. `--json` works for all three.

Undo lasts as long as an open session, so a finished CLI command can't be undone. Keep the project
folder in Git to go back.

The shared Rust session makes the same edits with undo and redo. It can also align shapes on an edge or
centre line, change a shape's geometry or layer, place arrays, remove instances, and create or remove
ports. GDSII export refuses a layout with nets or ports.

## Connecting an AI agent

`siliconcraft-mcp` serves one project to an MCP client over standard input and output. Build it with
`cargo build --release -p siliconcraft-mcp` and add it to your client's list of servers. Many clients read
this form:

```json
{
  "mcpServers": {
    "siliconcraft": {
      "command": "/path/to/siliconcraft-mcp",
      "args": ["/path/to/amplifier", "--pdk", "/path/to/pdks/example/1.0.0"]
    }
  }
}
```

The agent can read the design and run DRC, and change nothing. You decide what else it may do:

- `--edit` lets it change the design and save it. Its edits stay in memory until it calls `project.save`,
  and edits that are not saved are lost when it disconnects. Undo takes back up to 200 edits since the
  server started, and fewer when the design is very large.
- `--export-dir <dir>` lets it write new GDSII files in that folder. It never replaces a file.

`--pdk` loads the project's installed package, which DRC, grid snapping and the layer list need. The
server reads the project when it starts, and doesn't see what another program saves later. If one did,
the agent's save is refused and yours is kept. As with every SiliconCraft program, opening a project
finishes a save that was interrupted, also without `--edit`.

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
