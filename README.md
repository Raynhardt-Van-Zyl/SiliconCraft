# SiliconCraft

**An open-source semiconductor design suite, from transistor to tapeout. Built in Rust.**

> **Status: early version.** On the command line you can draw a transistor circuit, check it, write its
> netlist and simulate it with ngspice. You can import and export layouts, check their design rules, find
> their nets, compare them with a netlist and look at them in a window. An AI agent can draw schematics and
> layouts and compare them over MCP. A simulation can include the capacitance of wires to the substrate, but
> no coupling and no resistance. You can't draw in a window yet, and there is no routing, placement or
> synthesis. The checks have been tried on the standard cells of
> [one real process](docs/ihp-sg13g2.md), but not compared with other tools, so don't rely on them for a
> tapeout. [CAPABILITIES.md](CAPABILITIES.md) lists what works and its limits, and
> [ARCHITECTURE.md](ARCHITECTURE.md) what is planned.

SiliconCraft aims to be a free, cross-platform EDA platform for designing, simulating, verifying and
laying out integrated circuits: schematic capture, physical layout, circuit simulation, DRC/LVS/PEX
and, later, digital implementation. Its first target is custom transistor-level design on open
process design kits (IHP SG13G2 first, then SKY130 and GF180MCU).

Like the Craft projects it builds on, it has one headless Rust engine that the desktop app, the command
line and an MCP server all drive, so people and AI agents work on the same design through the same
commands and undo history. A browser build is planned.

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

You need [Rust](https://rustup.rs) 1.95 or later and Git.

```sh
git clone https://github.com/Raynhardt-Van-Zyl/SiliconCraft
cd SiliconCraft
cargo build --release
```

The programs are then in `target/release`: `siliconcraft-cli`, `siliconcraft`, which is the window that shows
layouts, and `siliconcraft-mcp`. On Windows their names end in `.exe`. `cargo test --workspace` runs the tests.

The commands on this page work in Bash and in PowerShell. Run them in this folder and in this order, because
later ones use what earlier ones made. They start the programs with `cargo run`, which builds them first if it
has to. A check that finds something ends with exit code 2, and `cargo run` then adds an error message of its own.

## Creating and editing a project

Most commands need a PDK package, with the layers, rules, devices and models of a process. None comes with
SiliconCraft. The command `build-pdk` makes one for a real process from a copy of the public IHP Open PDK that you
download, as the page about [IHP SG13G2](docs/ihp-sg13g2.md) shows.

This page uses a small made-up package, from the page about the [package format](docs/pdk-package-format.md). Save
each block of that page in the folder `pdks/example/1.0.0`, as the file that its first line names. Then make a
project with it:

```sh
cargo run -p siliconcraft-cli -- new ./amplifier --name "Amplifier" --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- add-library ./amplifier analog
cargo run -p siliconcraft-cli -- info ./amplifier --pdk ./pdks/example/1.0.0 --json
```

`new` accepts a new or empty folder, and names the project after it if there is no `--name`. `add-library`
saves an empty library to an existing project. `info` with `--pdk` verifies that the package has not changed.
Without it, `info` shows the recorded lock, also when the package is unavailable. All three commands accept
`--json`, which reports the project name, design revision, technology lock and library names.

Without `--pdk`, `new` makes a project without a package. Such a project can get one later:

```sh
cargo run -p siliconcraft-cli -- new ./sketch
cargo run -p siliconcraft-cli -- add-package ./sketch --pdk ./pdks/example/1.0.0
```

`add-package` refuses a package that doesn't have every layer that the design uses, or that has a device with
the name of a drawn cell. Otherwise it lists these layers with the names that the package gives them. Check the
names, because it can't tell if a layer with the same number means something else, and a package can't be taken
away or replaced. `--dry-run` only shows the list.

A project is a folder of text files, and a finished command can't be undone. So keep the folder in Git to go
back. If two people change the project on two branches, run `merge` after every Git merge of the two, also when
Git reports no conflict. Git joins files and knows nothing of a design, so the project may not open before that.
`merge` knows cells by their names and takes each view whole from one branch. If both branches changed one view,
it stops and lets you choose, so two people should work on different views. It first copies the project as it was
to `before-merge-1` in the same folder, or to the next number. Its help has the commands to paste. They start the
program as `siliconcraft-cli`, so put its folder `target/release` in your `PATH` first:

```sh
cargo run -p siliconcraft-cli -- merge --help
```

## Looking at a layout

SiliconCraft has no window for drawing a layout yet. [Import one](#importing-a-layout-hierarchy), let the program
[draw the transistors of a schematic](#placing-the-layout-of-a-schematic), or let an
[AI agent](#connecting-an-ai-agent) draw it. For this page, a
[text file](docs/example-layout.jsonl) has the messages that an agent would send to draw a CMOS inverter. This
command passes them on, and so draws the cell `Amp` in the new project:

```sh
cat ./docs/example-layout.jsonl | cargo run -p siliconcraft-mcp -- ./amplifier --edit
```

It worked if the last answer has a `saved_revision`. Now look at the layout:

```sh
cargo run --release -p siliconcraft-desktop -- ./amplifier --cell Amp --library analog --pdk ./pdks/example/1.0.0
```

This opens a window with the cell and everything placed in it. Without `--cell`, the first layout with shapes
that is not placed in another one opens, and the list on the left has the others. Without `--pdk` the layers
have numbers instead of names. Build with `--release`: a debug build draws many times slower.

- **Moving.** Drag to move, turn the wheel to zoom at the pointer, and press `F` to see everything. The arrow
  keys move and `+` and `-` zoom.
- **Selecting.** Click a shape to see its layer, exact coordinates, cell, the path of instances to it, its
  stored net and the labels of its layer on it. Click again for the shape below it. Nothing is extracted for this, so
  shapes that touch are not reported as connected. `siliconcraft-cli nets` does that.
- **Layers.** Each has a checkbox, and "All" and "None" switch them together.

The window shows the project as it was when it was opened, and changes nothing in it.

A pixel is lit where a shape covers any part of it. So a gap narrower than a pixel can disappear, and two
wires that are close can look joined: zoom in before you conclude that they touch. Shapes smaller than a pixel
are drawn merged and never left out. The lines at the bottom say how many are merged, and how many are drawn
approximately, such as sloped wires and wires with round ends. Those have dashed edges. When a view holds more
than one picture can show, the unfinished part has an edge and stripes.

The work for a picture has a limit, so a large design does not stop the window. On an Intel Core Ultra 7 255H
laptop the limit is about half a second, or 0.8 s with 900 layers. There, at 1920 x 1200 pixels, a million
rectangles took 0.05 s and a million placed cells of 12 shapes 0.4 s. A window of more than 2^24 pixels, as on
an 8K screen, is drawn only in part and says so.

`--picture` writes the same drawing to a PNG file and opens no window. It needs no display:

```sh
cargo run --release -p siliconcraft-desktop -- ./amplifier --cell Amp --picture amp.png --size 1600x1000 --area "-500,-600,1100,1300"
```

`--area` is in nanometres. In a picture a label is one pixel in the colour of its layer, so on a shape of that
layer it can't be seen. An existing file is never replaced. The exit code is 0 when the picture shows
everything, 2 when something is missing in it, which the output names, and 1 when nothing was written.
`siliconcraft --help` lists all options.

The window needs OpenGL 2.0 and a font of the system (`--font` names another one). It has been tried on
Windows only.

## Exporting a layout hierarchy

Export the layout cell `Amp` of the `analog` library and its reachable masters to a new GDSII file, with
explicit layer mappings:

```sh
cargo run -p siliconcraft-cli -- export-gds ./amplifier Amp ./amplifier.gds --library analog --layer-map 1=1/0 --layer-map 2=2/0 --layer-map 3=3/0 --layer-map 4=4/0 --layer-map 5=5/0 --layer-map 10=10/0 --layer-map 11=11/0 --json
```

`11=11/0` maps native layer 11 to GDSII layer 11 and datatype 0. Repeat `--layer-map` for every
native layer used in the hierarchy. In a project with a package, `--pdk <package folder>` can take the place of all of
them. It maps every layer that the package declares. A label's text type is the mapped datatype. `--gds-library` sets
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

Import a GDSII file into a library in an existing project, with the same `--layer-map` or `--pdk` as for export. These
commands read the file from above into a new library:

```sh
cargo run -p siliconcraft-cli -- add-library ./amplifier copies
cargo run -p siliconcraft-cli -- import-gds ./amplifier ./amplifier.gds --library copies --layer-map 1=1/0 --layer-map 2=2/0 --layer-map 3=3/0 --layer-map 4=4/0 --layer-map 5=5/0 --layer-map 10=10/0 --layer-map 11=11/0 --json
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

A native shape does not touch itself, but a ring in a GDSII file is often one boundary with a cut line
to its hole. The import divides such a boundary into rectangles, or into polygons if it has sloped edges,
for example a seal ring with chamfered corners. The area stays exactly the same, and `warnings` says how
many boundaries were divided. The polygons only have corners where the boundary has points. The
rectangles can have new corners, but only on whole nanometres. A boundary that winds around some area
twice, or around two areas in opposite ways, is refused, because programs fill it differently. So is one
with sloped edges that cross.

The file may end with null bytes, which some tools use to fill the last block. The import accepts up to
64 MiB of them and refuses anything else after the end of the library.

### OASIS

`export-oasis` and `import-oasis` do the same with OASIS files, which are smaller, and take the same `--layer-map` or
`--pdk`. `--gds-library` and `--gds-limits` have no counterpart, because the format has no library name and no such
limits:

```sh
cargo run -p siliconcraft-cli -- export-oasis ./amplifier Amp ./amplifier.oas --library analog --layer-map 1=1/0 --layer-map 2=2/0 --layer-map 3=3/0 --layer-map 4=4/0 --layer-map 5=5/0 --layer-map 10=10/0 --layer-map 11=11/0
cargo run -p siliconcraft-cli -- add-library ./amplifier oasis
cargo run -p siliconcraft-cli -- import-oasis ./amplifier ./amplifier.oas --library oasis --layer-map 1=1/0 --layer-map 2=2/0 --layer-map 3=3/0 --layer-map 4=4/0 --layer-map 5=5/0 --layer-map 10=10/0 --layer-map 11=11/0 --json
```

Shapes that a file repeats become copies. Placements that a file repeats at even distances stay an array. The
format has no round wire ends, so the export writes a circle at each end, and the import reads those back. It
refuses any other circle, and instances with a magnification or an angle other than a quarter turn.

No other program has read these files yet, and no file of another program has been imported. So check a layout in
another tool before you pass it on.

## Importing and exporting cell abstracts

A LEF file has the abstracts of cells: the area of each, its pins and the areas it blocks. Save the example of
the page about [LEF abstracts](docs/lef-abstracts.md) as `./cells.lef`. Import it into a library with a native
layer for every LEF layer that the cells use:

```sh
cargo run -p siliconcraft-cli -- import-lef ./amplifier ./cells.lef --library analog --layer-map 11=met1
```

A cell that the library has by the same name keeps its layout and gets an abstract beside it. Other names become
new cells. If there are layouts, import them first. The file then has to say with `FOREIGN` that both use the same
coordinates, or its cell has to start at 0 0. The command warns about pins with no layout shape under them.
`--skip-layer OVERLAP` leaves out the geometry on the layer `OVERLAP`.

The whole file is imported or nothing is. Coordinates are kept exactly, and one that is not a whole number of
nanometres is refused with its line. Statements without a place in the design, such as antenna values and the
technology part, are counted and listed in the report. Unknown ones are refused.

```sh
cargo run -p siliconcraft-cli -- export-lef ./amplifier ./out.lef --library analog --layer-map 11=met1
```

This writes every abstract of the library to a new file, or only the cells given with `--cell`. The file has no
technology part and no `UNITS`, so read it with a technology file that has at least 1000 units per micrometre.
Both commands accept `--json`. The [same page](docs/lef-abstracts.md) says what is kept, counted and refused.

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
layers cross more than about half a million times.

The exit code is 0 when every checked rule passes, 2 when a rule is broken or no rule could be
checked, and 1 when the check could not run.

## Finding nets, shorts and opens

List which drawn conductors of a layout cell connect, through the cells placed in it as well:

```sh
cargo run -p siliconcraft-cli -- nets ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0
```

The package's conducting layers and vias decide what connects. Each of the cell's own labels names the
net of the conductor under it. That conductor is on the label's layer, or on the layer that the package
[gives as its conductor](docs/pdk-package-format.md#labels-and-pins-on-their-own-layers). Names that
differ only in the case of the letters A to Z are one name, and so are `gnd` and `0`, the ground, as in a
netlist. The report shows them as the labels write them. A name that no label on the conductor's own layer
gives is listed with the layer it comes from. The command reports:

- a short, which is a net with several names, with the shortest chain of shapes between its first name
  and the nearest other one;
- an open, which is a name on several nets, with the number of pieces and a label on each;
- loose ends: labels on no net, cuts that join nothing or leave a conductor they cover apart,
  rectangles without width or height, and pin shapes that are not wholly on their conductor.

A shape on a pin or label layer is a mark and connects nothing. If the process makes metal from it, draw it
on the metal's layer as well. Labels on such a layer name nothing while the package gives it no conductor,
and the report then says what to declare.

A shape inside a placed cell is named by the instances on the way down, such as
`X1/bars[2,0]/shape 17 of cell "LEAF" on metal1`, with the column and row of an array element. The
library is added when it is not the listed cell's.

This is not LVS, which has [a command of its own](#comparing-a-layout-with-a-netlist). It follows
conductors and knows no devices: diffusion stays connected under a gate, so a chain of shapes through a
transistor counts as a short. So the example has one, and the command ends with 2. A cell that places this one
can still connect the pieces of an open. Labels inside placed cells name no net, so run the command on those
cells too.

The exit code is 0 when nothing was found, 2 when there is a short, an open or a loose end, and 1 when
the command could not run. It is also 2 when labels name a net in fewer than two places, because no
short or open could have shown. A short needs two different names and an open needs one name in two
places, so a cell with one label on each net can exit with 0 although no open could have shown. The
report says which of the two it checked, and for how many names. Geometry that is not Manhattan stops the
command with an error that names the shape, if it is on a conducting or cut layer or on the pin or label
layer of a conductor. So does a cell that places more than 2^21 rectangles and labels, with an error that
gives their number.

The text lists up to 20 entries of each kind, and only counts the nets without a name. Of a chain or an
instance path with more than 11 parts it shows the first and last five. `--json` lists every net with its
shape count and first shape, whole chains and paths, and every finding. It stops after 64 MiB of entries.
`left_out` then counts the missing entries of each kind, and is empty when the report is complete.

The shared Rust session returns the same nets for a design that is not saved yet. It can look up the net
at a point or of a placed shape, and the rectangles or merged geometry of a net on each layer.

## Editing shapes

List a layout cell's shapes with their IDs, check them against the manufacturing grid of the project's
installed package, and snap them to it:

```sh
cargo run -p siliconcraft-cli -- shapes ./amplifier Amp --library analog
cargo run -p siliconcraft-cli -- off-grid ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- snap ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --shape 29
```

`shapes` prints each shape's ID, layer, kind and bounds in nanometres. `--layer` limits it to one native
layer. Shape 29 of the example is off the grid, so `off-grid` ends with 2. `snap` moves the shapes given with
`--shape`, or without it every shape that `off-grid` reports, and saves the project. Snapped shapes keep their
ID, layer and net. If one of them cannot be snapped, the command names it and changes nothing.

These commands cover the cell's own shapes. Run them on the cells placed in it too: the shapes and
positions of placed cells are not checked, and neither are labels. `off-grid` exits with 0 when no
shape is off the grid, 2 when one is, and 1 when the check could not run. A path whose outline is
unsupported, for example one with round ends, can stop `off-grid` and a `snap` without `--shape`. The
error names it, and the other shapes can still be snapped with `--shape`. `--json` works for all three.

The shared Rust session makes the same edits with undo and redo. It can also align shapes on an edge or
centre line, change a shape's geometry or layer, place arrays, remove instances, and create or remove
ports. GDSII and OASIS export refuse a layout with nets or ports.

## Drawing a schematic and writing its netlist

There is no schematic window yet, but the CLI can draw a transistor-level schematic, check it and write its
netlist. These commands make a CMOS inverter from nothing, in a project of its own:

```sh
cargo run -p siliconcraft-cli -- new ./inverter --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- add-library ./inverter work
cargo run -p siliconcraft-cli -- schematic create ./inverter INV --library work --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- schematic device ./inverter INV MN nmos_core --at "0,0" --set w=1u --set l=130n --library work --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- schematic device ./inverter INV MP pmos_core --at "0,600" --set w=2u --set l=130n --library work --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV MN.d MP.d --library work
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV MN.g MP.g --library work
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV MP.s MP.b --library work
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV MN.s MN.b --library work
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV "0,300" "400,300" --library work
cargo run -p siliconcraft-cli -- schematic wire ./inverter INV "-200,300" "-400,300" --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter INV A input "-400,300" --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter INV Y output "400,300" --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter INV VDD supply MP.s --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter INV VSS ground MN.s --library work
cargo run -p siliconcraft-cli -- schematic symbol ./inverter INV --library work
cargo run -p siliconcraft-cli -- schematic erc ./inverter INV --library work --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- schematic netlist ./inverter INV ./inverter.cir --library work --pdk ./pdks/example/1.0.0
```

`inverter.cir` then holds this subcircuit, after a comment with the revision and the PDK:

```spice
.subckt INV A Y VDD VSS
MN Y A VSS VSS nmos_core_model w=1u l=130n
MP Y A VDD VDD pmos_core_model w=2u l=130n
.ends INV
```

Each command opens the project, makes one edit and saves. A refused edit changes nothing and says why. If a
file error stops the save, the message says whether the edit is saved all the same.
`schematic --help` lists every action, `schematic list` prints what is in a schematic with its nets and IDs,
and `--json` works for all of them.

- **Places.** A place is a pin as `INSTANCE.PIN`, or a point as `X,Y` in whole schematic units, which have no
  physical length. The first use of a device draws its symbol, with the pins 200 from the middle. The quotes
  around points are for PowerShell, which splits words at commas.
- **Wires.** A wire connects what is at its two ends and nothing else. It has one bend at most and takes the
  side that is free. If neither is, the command says what is in the way of each, and two wires through a
  free point go around it. Dots are added where wires meet.
- **Parts.** A device is placed with `device` and a cell of your own with `place`. If a pin would touch
  something, the command refuses unless you add `--connect`. `move` leaves the wires where they are.
- **Names.** `label` names a net, and two nets with one name are one. `port` labels the net too, and the ports
  are in the netlist in the order you added them. Names are letters, digits and `_`. SPICE ignores case and
  starts the name of a part with the letter of its kind, so a transistor `1` can't be beside one named `M1`.
- **Parameters.** Values are written to the netlist as you give them, and most models read `w=1` as one metre.
  `set` changes them. The netlist refuses a device that lacks a parameter its package requires.

`erc` checks the cell and the schematics of the cells in it for open pins, floating inputs, outputs that are
connected together, two names on one net and other faults. The exit code is 0 when all of them passed, 2 when
one failed or has nothing drawn, and 1 when the check could not run. It doesn't check parameter values,
voltages or which supply a bulk is on, and a transistor's drain counts as something that drives a net.

`netlist` never replaces a file. It also runs `erc`, and exits with 2 when the file is written but the check
did not pass. No file is written when a net or a parameter is in doubt, and the exit code is then 1. The file
only defines subcircuits and has no `.end`. Add the models of the PDK, sources and an analysis in a file of
your own that includes it, or let [`simulate`](#simulating-a-drawn-circuit) put them together.

The devices are cells in a library that has the name of the PDK. A cell of yours can't have the name of a
device. The shared Rust session makes the same edits with undo and redo.

## Simulating a drawn circuit

The CLI runs a drawn cell in [ngspice](https://ngspice.sourceforge.io), which you install yourself. What is
around the cell comes from a testbench, a SPICE file of your own. This one sweeps the input of the inverter from
above. Save it as `./inverter_dc.cir`:

```spice
Transfer curve of the inverter
VDD vdd 0 1.8
VIN in 0 0
X1 in out vdd 0 INV
.dc VIN 0 1.8 0.1m
.save v(in) v(out) i(VDD)
.end
```

These commands simulate it with the typical and the slow transistors of the example package:

```sh
cargo run -p siliconcraft-cli -- simulate ./inverter INV --library work --pdk ./pdks/example/1.0.0 --testbench ./inverter_dc.cir --corner typical --measure "max v(out)" --measure "min v(out)" --measure "cross v(out) falling 0.9" --measure "min i(vdd)" --waveforms ./inverter_typical.csv
cargo run -p siliconcraft-cli -- simulate ./inverter INV --library work --pdk ./pdks/example/1.0.0 --testbench ./inverter_dc.cir --corner slow --measure "max v(out)" --measure "min v(out)" --measure "cross v(out) falling 0.9" --measure "min i(vdd)" --waveforms ./inverter_slow.csv
```

With ngspice 42 the reports have these values:

```text
typical
  max v(out) = 1.8000011885412608 V
  min v(out) = 1.809999996940503e-9 V
  cross v(out) falling 0.9 = 0.8777475053397087 V
  min i(vdd) = -5.4868189854449724e-5 A
slow
  max v(out) = 1.7999999967334077 V
  min v(out) = 2.451041661248719e-9 V
  cross v(out) falling 0.9 = 0.8784483409009036 V
  min i(vdd) = -2.38528284611537e-5 A
```

`cross` is the input voltage where the output passes half the supply, and `i(vdd)` is negative because the
supply delivers current. Calculated by hand from the parameters of these models, the inverter switches at
0.87771 V with 54.87 uA in the typical corner, and at 0.87846 V with 23.86 uA in the slow one. The sweep has
steps of 0.1 mV, and ngspice stops at an error of some microvolts unless `.options` asks for less.

- **Testbench.** An `X` line places the cell by name, with a net for each port in the order that
  `schematic netlist` prints. The file has one analysis: `.op`, `.dc`, `.ac dec` or `.tran`. The netlist of the
  cell and the models of the corner are added to it, so it needs no `.include`. Cards that could start a program
  or read another file are refused, and so are names that the testbench and the design or its PDK both define.
  `gnd` is another name for the net `0`, the ground. ngspice connects a port `gnd` of a subcircuit to it as well,
  so an `X` line that connects such a port to another net is refused.
  Random values, such as `agauss` in a `.param`, differ from run to run unless `.options` has a `seed`.
- **Corner.** `--corner` names a process corner of the PDK package. It can be left out if there is only one. A
  model library that includes further files is refused, which rules out some PDKs as they are shipped.
- **Measurements.** `simulate --help` lists what `--measure` takes: values, extremes, averages, crossings, delays,
  rise times and bandwidths. Each is printed with its unit and every digit. `--waveforms` writes all signals to a
  new CSV file, with the numbers as ngspice wrote them.
- **Derived signals.** `--derive "gain = v(out)/v(in)"` calculates a signal from others for each point of the sweep.
  With an `.ac` testbench, `--measure "bandwidth gain"` can then use it, and `--waveforms` writes it too. The sweep
  above can't give this gain, because `v(in)` starts at 0 there. The report shows the unit where the expression settles
  one. An expression that can be read in two ways, such as `-2^2` or `v(net-1)`, is refused, and
  `simulate --help` lists the functions and what to write.
- **ngspice.** It is the program in `--ngspice`, in the environment variable `SILICONCRAFT_NGSPICE`, or in `PATH`.
  SiliconCraft has been tried with ngspice 42 on Linux only. On Windows, give the console program,
  `ngspice_con.exe`, which has not been tried yet. If you have ngspice inside WSL, build SiliconCraft there and
  run it there.
- **Files.** The files of a run are in a temporary folder. It is removed after a good run and kept with the log
  after a failed one. `--run-folder` names a new folder that is always kept.

The report names the revision, the corner, the version of ngspice and the SHA-256 of the PDK, the testbench and
the circuit that ran. `erc` runs too. The exit code is 0 when it passed, every signal was derived and every
measurement was taken, 2 when the result is there but one of these is not so, and 1 when there is no result.

## Comparing a layout with a netlist

Find the MOS transistors of a layout cell and the cells placed in it, and compare them and their nets with a
subcircuit of an ngspice netlist file (layout versus schematic). The layout `Amp` matches the netlist of the
inverter drawn above:

```sh
cargo run -p siliconcraft-cli -- lvs ./amplifier Amp --library analog --pdk ./pdks/example/1.0.0 --netlist ./inverter.cir --top INV
```

The package's devices say which layers make a transistor. Its channel has to be a rectangle with diffusion
along two opposite sides, under exactly the implants, wells and markers of one device. The net of its bulk
comes from the taps in its well or in the substrate. The cell's own labels name the nets, by the same rule as
for [`nets`](#finding-nets-shorts-and-opens). The ports are those of the layout view, or every labelled net if
it has none.

`gnd` and `0` are two names of one net, the ground, in the netlist and on labels. Pieces of metal with these
labels that do not connect are reported. A cell of the netlist with a port `gnd` on a supply such as `vss` is
compared as the netlist connects it. The report says so, because ngspice connects that port to the ground instead.

Everything that this leaves open is a finding with its place and reason, such as a bent gate, a layer that
covers half a transistor, a transistor in a well without a tap, a pin that is not on its metal, or one name on
two nets. While there is a finding the result is incomplete and never a match. The report then shows how the
rest compares, which proves nothing.

Each finger is one transistor. If the schematic has one transistor for all fingers, `--merge multipliers`
combines equal ones for `m=2`, and `--merge widths` adds up their widths. Only `w` and `l` are compared, and a
schematic that sets another parameter mismatches. The exception is a number of fingers such as `ng`, if the package
says that `w` is the width of all of them. `w=2u ng=2` is then compared as two fingers of 1 um, or with `--merge widths`
as 2 um in any number of fingers. `--ignore ad` leaves the areas `ad` and `as` out of the comparison, and the report
says that they were.

The report lists what the verdict depends on, such as merges, default parameters, the ports, names from labels
on another layer than their conductor, and the net of the substrate. It also lists what it does not cover:
declared devices that cannot be recognised, models that several devices share, layers that took no part, and
wells with neither a transistor nor a tap. Differences come with the channels of the layout transistors they are
about, or of the first one after a merge. The text has up to 20 entries of each kind and `--json` up to 64 MiB
of them. The first line of the netlist is its title and is shown, because a device on that line is not read.

The netlist may be a testbench: models, sources and analyses beside the compared subcircuit play no part, and
models are compared by name alone. A source inside it is refused, because no layout has one.

A transistor that the package declares as a subcircuit can be on an `X` line or on an `M` line, as schematic
tools write it for LVS. The report counts the `M` lines, because ngspice needs an `X` line there.

The exit code is 0 only for a match. It is 2 when the two differ, when the comparison is undecided or when the
layout is not understood, and 1 when the command could not run, as for a netlist of more than 16 MiB.

Resistors, capacitors, diodes and bipolar devices are not recognised, and a drawn resistor counts as a wire. A
gate that does not reach beyond the active still counts as a transistor, so run `drc` as well. The results have
not been compared with a reference LVS tool, and a match is not a sign-off result.

## Finding a transistor in the layout and back

Ask where an instance or a net of a cell's schematic is in the layout of the same cell, or what a point of the
layout belongs to in the schematic. The cell needs both. On this page they are in two projects, so the first
commands import the layout `Amp` into the project of the inverter, and draw its schematic with `INV` as `X1`:

```sh
cargo run -p siliconcraft-cli -- import-gds ./inverter ./amplifier.gds --library work --layer-map 1=1/0 --layer-map 2=2/0 --layer-map 3=3/0 --layer-map 4=4/0 --layer-map 5=5/0 --layer-map 10=10/0 --layer-map 11=11/0
cargo run -p siliconcraft-cli -- schematic create ./inverter Amp --library work --pdk ./pdks/example/1.0.0
cargo run -p siliconcraft-cli -- schematic place ./inverter Amp X1 INV --at "0,0" --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter Amp A input X1.A --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter Amp Y output X1.Y --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter Amp VDD supply X1.VDD --library work
cargo run -p siliconcraft-cli -- schematic port ./inverter Amp VSS ground X1.VSS --library work
cargo run -p siliconcraft-cli -- probe ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --instance X1/MN
cargo run -p siliconcraft-cli -- probe ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --net Y
cargo run -p siliconcraft-cli -- probe ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --at "60,500"
```

The first answer is the transistor `M_0_0`, with its channel from (0, 0) to (130, 1000) nm. The last one leads from
a point in that channel back to `X1/MN`, and to the net `A` of the gate over it.

`--instance X1/MN` and `--net X1/A` go down through placed cells, and `--instance X1` asks for a whole block.
The points and boxes are in nanometres in the cell's own layout. An answer has the transistors and nets of both
sides, the box of each channel, and the placed shapes that form it.

The command compares the two sides as [`lvs`](#comparing-a-layout-with-a-netlist) does, and each answer says what it
rests on:

- **They match.** One transistor on each side is certain. Where the comparison cannot tell several apart, such as
  equal ones in parallel, all of them are listed and none is picked.
- **They differ, or the layout is not finished.** A transistor is still found if all its nets have the same names
  on both sides and nothing contradicts them, so label the nets early. That answer isn't certain.
- **There is no counterpart.** The answer says whether the transistor is not drawn or extra, whether others of its
  model are drawn with other connections, or that this is not known.

`--merge` combines parallel fingers first, and `--ignore` leaves a parameter out, both as in `lvs`. An instance with
the width of several fingers, such as `w=2u ng=2`, can only match with `--merge`. It then leads to all of its fingers,
and each finger leads back to it. Without a match the answer says how many channels are drawn and how many the instance
asks for. The exit code is 0 when the answer is certain, 2 for every other answer, and 1 when the command could not
run or there is no such instance or net. `--json` gives full lists.

Resistors, capacitors and other devices that LVS does not recognise have no counterpart, and neither has a placed
layout cell as a whole. No net of the schematic can be called `gnd` or `0`, because its netlist is refused then. A
layout net with that label is still found if the connections agree.

The shared Rust session answers the same questions for a design that is not saved yet and for a placed shape. It
compares once for many questions, and refuses to use the result after an edit
([ADR 0007](docs/adr/0007-cross-probing.md)).

## Placing the layout of a schematic

`place-layout` draws the transistors of a cell's schematic from the rules of the package and places them in the
layout of the cell. A cell without a layout gets one, as `INV` does here:

```sh
cargo run -p siliconcraft-cli -- place-layout ./inverter INV --library work --pdk ./pdks/example/1.0.0 --missing
cargo run -p siliconcraft-cli -- probe ./inverter INV --library work --pdk ./pdks/example/1.0.0 --instance MN
```

`--missing` places every instance that has no placed cell yet, and `--instance MN` places that one. The report lists
the metal of each pin. Nothing is connected: the wires are yours to draw. The transistors stand in a row with the
distance that the spacing rules of the package ask for, and the report says what nothing checked.

- **Size.** It comes from `w`, `l`, `m` and the number of fingers, exactly. A size that isn't a whole number of
  nanometres is refused, and so is a parameter that the drawing would not show, such as `ad`, unless `--ignore` names it.
- **What is placed.** An instance of a cell of your own gets the layout of that cell. Resistors, capacitors and other
  devices are refused, and you draw them by hand.
- **Generated cells.** They are in the library with the name of the PDK, and equal transistors share one. So an edit of
  one changes every transistor that uses it. It is never overwritten, and the next transistor of that size gets a new
  cell.
- **After a change.** Run the command again: it places what is missing, and says which cells are no longer what the
  schematic asks for. `--instance MN --replace` puts the right one in the same place.

The project records which instance each cell was placed for. **SiliconCraft 0.2.0 and older refuse to open a project
with such a record.** In a session, one undo takes back the cells and their records together.

A record says what was meant and not what is drawn. So `probe` shows the placed cell apart from its answer, with what
the comparison says about it. Here there are no wires yet, so the comparison can't tell, and `probe` ends with 2. If
the drawing contradicts the record, for example because the wires of two transistors are exchanged, `probe` says as
which instance the cell is connected and doesn't follow the record. `lvs` never uses it
([ADR 0010](docs/adr/0010-layout-of-an-instance.md)).

`place-layout --help` has the other options, such as `--at` for a position and `--dry-run`. It exits with 0 when every
asked instance has its layout, 2 when something that was there before needs a look, and 1 when it refused and
nothing changed.

## Simulating a circuit with the wires of its layout

The wires of a drawn circuit are ideal. `pex` calculates the capacitance that the wires of its layout have to the
substrate, and `simulate --parasitics` adds it to the circuit. This shows how much slower the inverter gets with
the wires in `Amp`. Its input steps up within 1 fs, and its output drives 1 fF. Save it as `./amp_step.cir`:

```spice
Step response of the inverter in Amp
VDD vdd 0 1.8
VIN in 0 PULSE(0 1.8 1p 1f 1f 1n 2n)
X1 in out vdd 0 Amp
CL out 0 1f
.tran 1f 5p
.save v(in) v(out) i(VDD)
.end
```

The first command lists the values and writes them to a file. The others simulate without the wires and with them:

```sh
cargo run -p siliconcraft-cli -- pex ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --into ./amp.spef
cargo run -p siliconcraft-cli -- simulate ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --testbench ./amp_step.cir --corner typical --measure "delay v(in) rising 0.9 to v(out) falling 0.9"
cargo run -p siliconcraft-cli -- simulate ./inverter Amp --library work --pdk ./pdks/example/1.0.0 --testbench ./amp_step.cir --corner typical --measure "delay v(in) rising 0.9 to v(out) falling 0.9" --parasitics
```

These are some lines of the report of `pex`:

```text
  "VDD": 0.342 fF
  "VSS": 0.234 fF, which adds nothing, because the substrate is on this net
  "Y": 0.171 fF
  "A": 0.105 fF
Added to the circuit: 3 capacitor(s) with 0.618 fF together, each to "VSS", on which the substrate is
```

With ngspice 42 the reports have these values:

```text
without wires
  delay v(in) rising 0.9 to v(out) falling 0.9 = 1.4054524644958649e-12 s
with wires
  delay v(in) rising 0.9 to v(out) falling 0.9 = 1.6460263052701009e-12 s
```

The transistors of the example package have no capacitance of their own, so the delay grows with the capacitance at
the output alone. That is 1 fF without the wire and 1.171 fF with it, and the delay is 1.171 times as long.

- **What a value is.** The capacitance of each wire as if it were alone above the substrate: its area and the length of
  its outline, each times a value that the PDK package declares for the layer. It shows which nets have the most wire and
  roughly what the wires cost. It is neither an upper nor a lower bound, because wires near each other add coupling
  and take away capacitance to the substrate.
- **What is not in it.** Coupling between wires, the resistance of wires, contacts, vias and wells. The report says how
  much of each wire is under or over another layer, but not what is beside it. The values are the same at every corner.
- **Junctions.** A simulation has the capacitance of a transistor's source and drain only if the schematic sets `ad`,
  `as`, `pd` and `ps`, or if the model works them out. The report counts the transistors that lack one. Such a
  schematic matches its layout only with `--ignore ad` and `--ignore pd`, because `lvs` does not extract them.
- **Names.** The layout has to match the schematic, since only that says which net of the circuit a wire is. Without a
  match `pex` still lists the values under the labels of the layout, and says so. It writes no file then, and
  `simulate --parasitics` refuses.
- **Package.** The package has to [declare the values](docs/pdk-package-format.md#capacitance-of-wires). Those of the
  example are made up. The package that `build-pdk` makes for IHP SG13G2 has none, so `pex` refuses it.
- **File.** `--into` writes one capacitor for each net to a new SPEF file.

The exit code of `pex` is 0 when the layout matches and every layer with wire on its nets has a value, 2 when one of
these is not so or when `--into` finds no wire to write, and 1 when there is no result.
[ADR 0009](docs/adr/0009-parasitic-extraction.md) has the formula and the reasons.

## Reading a SPICE testbench

`simulate` reads a testbench with the Rust crate `siliconcraft-netlist`, which other programs can use too. It is
not on crates.io, so add it with
`cargo add siliconcraft-netlist --git https://github.com/Raynhardt-Van-Zyl/SiliconCraft`. The crate reads a
whole testbench in SPICE3 or ngspice syntax, with its sources, models, analyses and options, works out the
parameters exactly, and writes it again. The lines after the first one go in a function that
returns `Result<(), Refusal>` and ends with `Ok(())`:

```rust
use siliconcraft_netlist::{Dialect, Refusal, TimeFunction, parse, parse_spice_number, resolve_parameters, write};

let text = "\
RC low-pass
.param vdd=1.8
V1 in 0 PULSE(0 {vdd} 1n)
R1 in out 1meg
C1 out 0 0.0123434f
.tran 1p 10n
.end
";
let netlist = resolve_parameters(&parse(text, Dialect::Ngspice)?)?;
let function = netlist.devices[0].stimulus.as_ref().and_then(|stimulus| stimulus.function.as_ref());
assert!(matches!(function, Some(TimeFunction::Pulse { pulsed, rise: None, .. }) if pulsed == "1.8"));
let farads = netlist.devices[2].value.as_deref().unwrap_or_default();
assert_eq!(parse_spice_number(farads)?, "0.0000000000000000123434");
assert_eq!(parse(&write(&netlist, Dialect::Ngspice)?, Dialect::Ngspice)?, netlist);
```

A card that has no place in the result is refused with its line number, and none is dropped. Control
blocks and code models stay refused, because they can run programs.

## Connecting an AI agent

`siliconcraft-mcp` serves one project to an MCP client over standard input and output. It has been tested with
a scripted client, but not with an AI client yet. Build it with `cargo build --release -p siliconcraft-mcp` and
add it to your client's list of servers. Many clients read this form:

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

The agent can read the design, run DRC and the electrical rule check, find the nets of a layout, and
compare a layout with a schematic of the project or with a netlist that it passes as text. It changes
nothing. You decide what else it may do:

- `--edit` lets it change the design and save it. Its edits stay in memory until it calls `project.save`,
  and edits that are not saved are lost when it disconnects. Undo takes back up to 200 edits since the
  server started, and fewer when those edits replaced more than about 1 GiB of the design.
- `--export-dir <dir>` lets it write new GDSII and netlist files in that folder. It never replaces a
  file.

An agent draws a circuit with the same edits as [the CLI](#drawing-a-schematic-and-writing-its-netlist),
and names places the same way, as `INSTANCE.PIN` or a point. It cannot see the drawing, so each answer
says where the pins of a placed part are and what the edit connected. `schematic.commit_edits` makes up to
200 edits as one step to undo.

A comparison only reads as a match if it is one. When a part of the layout was not understood, or no answer
was found, the result says that this is no match, as the `lvs` command does. The results of all checks are
stale after any edit. No tool reads a file that the agent names: a netlist to compare with has at most
262,144 characters, and one that includes another file is refused. The agent cannot run simulations, import
files, write OASIS or use `probe` and `merge` yet.

`--pdk` loads the project's installed package. Every check, PDK devices, netlists, grid snapping and the
layer list need it. The server does one call at a time, so a check of a large layout keeps the agent waiting.
It reads the project when it starts, and doesn't see what another program saves later. If one did, the
agent's save is refused and yours is kept. As with every SiliconCraft program, opening a project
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
