# IHP SG13G2

SiliconCraft can make a [PDK package](pdk-package-format.md) for a real process, the 130 nm process SG13G2 of IHP, from the
public [IHP Open PDK](https://github.com/IHP-GmbH/IHP-Open-PDK). You download the PDK yourself. SiliconCraft contains no layer
number, limit or rule text of it, only the names of its layers and rules and what they mean.

The package is experimental. **Its results have not been compared with IHP's own rule deck or with any other tool, and most
rules of the process are not checked. A clean result is no sign-off.**

The commands on this page start with `siliconcraft-cli`. [Build SiliconCraft](../README.md#building) first, and put its
folder `target/release` in your `PATH`.

## Get the PDK

This page was written for the revision of 10 November 2026. The download is about 500 MB:

```sh
git clone https://github.com/IHP-GmbH/IHP-Open-PDK
git -C IHP-Open-PDK checkout e73adb4045731ddec21634146d536380057f6a26
```

## Build the package

```sh
siliconcraft-cli build-pdk ihp-sg13g2 IHP-Open-PDK --into packages
```

```text
Built the package ihp-sg13g2 e73adb404573-1
...
From revision e73adb4045731ddec21634146d536380057f6a26 of the PDK, as its .git folder says. Files changed since the checkout do not show there
Rules that drc checks 80
Rules that nothing checks 512. The package lists each one with the reason
  227 that no kind of rule can say
  273 about layers that are left out
  3 that hold wherever a checked rule holds
  7 for the largest size of something whose smallest size is checked
  1 that allow more in one place than a checked rule
  1 for the settings that no rule of the PDK explains
Layers left out 337. import-gds refuses a layout that uses one. provenance.toml lists them
The numbers and texts come from the PDK, under the licence in the file LICENSE of the package
Nothing here was compared with the official rule deck of the process. A clean check is no sign-off
```

The package is the folder `packages/ihp-sg13g2/e73adb404573-1`. Its version is the start of the PDK's revision and the number of
SiliconCraft's mapping. The PDK is only read, and an existing package is never replaced. The same files give the same package on
every computer. A copy without its `.git` folder does not say its revision, so add `--revision <commit>`. The package then says
that you stated it, which makes it another package than one from a Git copy. If a build is stopped halfway, its folder has no
`pdk.toml` and is no package. Delete it and build again.

The build reads these files, and `provenance.toml` in the package has the SHA-256 of each. That of a text file is the hash with LF
at the end of its lines. Git may check the files out with CRLF, and `sha256sum` then shows another one:

- `LICENSE` and `AUTHORS`, which are copied
- `ihp-sg13g2/libs.tech/klayout/tech/sg13g2.lyp` for the layers
- `main_rules.md`, `extra_rules.md` and `precheck_rules.md` in `ihp-sg13g2/libs.tech/klayout/tech/drc/docs` for the rules
- `ihp-sg13g2/libs.tech/klayout/tech/drc/rule_decks/sg13g2_tech_default.json`, which has the limits a second time
- `cornerMOSlv.lib`, `cornerMOShv.lib`, `sg13g2_moslv_mod.lib` and `sg13g2_moshv_mod.lib` in `ihp-sg13g2/libs.tech/ngspice/models`
  for the transistors
- `ihp-sg13g2/libs.doc/doc/SG13G2_os_layout_rules.pdf`, only to see whether it is the document that the mapping was written from

A rule is checked only if the PDK words it as it did when its kind was chosen. Most limits are there twice, in a table and in the
settings, and then both have to agree. If another revision of the PDK differs in a rule, layer or transistor that matters, the
build stops and lists the differences. Somebody then has to read the changed rules and update
`crates/pdk/src/build/ihp_sg13g2.rs`.

## Check a cell

These commands make a project, import the 84 standard cells of the PDK and check the smallest inverter:

```sh
siliconcraft-cli new cells --pdk packages/ihp-sg13g2/e73adb404573-1
```

```text
Created project "cells" in cells
```

```sh
siliconcraft-cli add-library cells std
```

```text
Added library "std" at revision 1
```

```sh
siliconcraft-cli import-gds cells IHP-Open-PDK/ihp-sg13g2/libs.ref/sg13g2_stdcell/gds/sg13g2_stdcell.gds --library std --pdk packages/ihp-sg13g2/e73adb404573-1
```

```text
Imported "sg13g2_a21o_1" (ID 2), "sg13g2_a21o_2" (ID 4), ...
The file has records that the design could not keep:
  PRESENTATION on TEXT: 455, first at byte 4822 in structure "sg13g2_a21o_1"
  STRANS on TEXT: 455, first at byte 4828 in structure "sg13g2_a21o_1"
  MAG on TEXT: 455, first at byte 4834 in structure "sg13g2_a21o_1"
  PROPATTR and PROPVALUE on BOUNDARY: 84, first at byte 5242 in structure "sg13g2_a21o_1"
Warning: BOUNDARY elements that touch themselves and became rectangles, with the same area: 1, first at byte 172146 in structure "sg13g2_dfrbpq_2"
```

The design rule check names all 80 rules that it ran and all 512 that it did not:

```sh
siliconcraft-cli drc cells sg13g2_inv_1 --library std --pdk packages/ihp-sg13g2/e73adb404573-1
```

```text
DRC of cell "sg13g2_inv_1" in library "std" at revision 8470
Passed the checked rules only
80 rule(s) checked, 512 not checked
...
Technology ihp-sg13g2 e73adb404573-1 (SHA-256 69482b9b3669298b00a809078561bafcdad7fc684c5387225ad3b27b7169c0c7)
Tool SiliconCraft native DRC 0.2.0
```

The PDK has the circuit of each cell as well. The netlist gives the width of all gate fingers of a transistor together, and
`--merge multipliers` lets the comparison put fingers together that are in parallel:

```sh
siliconcraft-cli lvs cells sg13g2_inv_1 --library std --pdk packages/ihp-sg13g2/e73adb404573-1 --netlist IHP-Open-PDK/ihp-sg13g2/libs.ref/sg13g2_stdcell/cdl/sg13g2_stdcell.cdl --top sg13g2_inv_1 --merge multipliers
```

```text
LVS of cell "sg13g2_inv_1" in library "std" at revision 8470
Against subcircuit "sg13g2_inv_1" of IHP-Open-PDK/ihp-sg13g2/libs.ref/sg13g2_stdcell/cdl/sg13g2_stdcell.cdl, whose title is "************************************************************************"
Matched: 2 device(s) and 4 net(s) correspond
...
```

The netlist in `spice/sg13g2_stdcell.spice` also gives the area and the edge of each source and drain, which a layout does not give
here. Leave them out with `--ignore ad --ignore pd`, which also covers `as` and `ps`.

A cell can get a schematic beside its layout with the `schematic` commands. A transistor is one instance there. Its `w` is the
width of all of its gate fingers and its `ng` their number, as in the CDL netlist. `probe` with `--merge multipliers` then leads
from the NMOS transistor of `sg13g2_inv_4` to its four fingers, and from a point in any of them back to it. Without the merge it
finds them by the names of their nets, and the answer is not certain. The
[README](../README.md#finding-a-transistor-in-the-layout-and-back) shows how to ask.

## What the package covers

**Design rules.** Widths, spacings, areas, margins and extensions of single layers and pairs of layers, for transistors, contacts,
the seven metals and their vias, and the opening of the passivation. `rules.toml` in the package has every other rule of the PDK as
an unsupported one, with the reason. Among them are:

- rules that need nets, such as the larger spacing of wells on different nets, antenna rules and latch-up
- rules for a part of a layer, such as the margin of a well around p+ active. Most rules about wells are of this kind
- rules that depend on the width and length of a line, on the number of cuts, or on more margin at the end of a line. **The margin of
  metal at the end of a line around a contact or via is one of them**
- largest sizes, densities, slits, rules about 45 degree lines, and rules for fill, pads and the seal ring

The settings of the rule deck also have numbers that no table and no document explains, such as `NW_a1` and `pSD_h`. They may be
limits of rules that only the deck has. Nothing checks them. The package names all of them in one entry, `unexplained settings`.

Some notes on the rules that are checked:

- A contact in active that keeps `Cnt.c.digibnd` and breaks only `Cnt.c` is no error inside the layer DigiBnd, where the PDK allows
  the smaller margin. SiliconCraft does not look at DigiBnd and reports `Cnt.c` everywhere.
- Between corners SiliconCraft measures the straight distance. The rules document does not say how it measures there.
- The rules about the manufacturing grid are not part of `drc`. The command `off-grid` checks the corners of shapes.
- A sloped line on a checked layer makes `drc`, `nets` and `lvs` refuse the cell, although the process allows 45 degree metal.

**Layers.** Active, gates, p+ implant, n-well, thick gate oxide, contacts, metals, vias, passivation, their pins and labels, and
markers that change nothing: 41 of the 378 layers in the PDK's list. `import-gds` refuses a layout with a shape on any other layer
and names its numbers, because it could change a net, a device or a rule. So a layout with fill, pads, a seal ring, resistors,
capacitors or bipolar transistors cannot be imported yet. `lvs` lists the markers that it did not read, and `drc` does not.

**Devices.** `sg13_lv_nmos`, `sg13_lv_pmos`, `sg13_hv_nmos` and `sg13_hv_pmos`. A schematic can give them `w`, `l`, `ng` and `m`,
and no other parameter of their models, such as the area of a drain. The size limits are for one gate finger. The models
of the PDK say this about their smallest width, and nothing about their largest. The versions of these transistors for high
frequency have no layer of their own, so a layout always counts as the normal ones. `lvs` accepts a tap that abuts a source if it
holds a square of the size that the PDK asks for. The silicide on top connects such a tap with the source. A layout with the layer
that blocks the silicide cannot be imported.

**Nets.** `nets` keeps source and drain connected under a gate, so it reports a short in nearly every cell. Use `lvs` for cells with
transistors. The process also makes a buried layer below wide n-wells. No command checks that it is whole.

**Simulation.** The package has no process corners, so `simulate` refuses. The models of the PDK include other files and need a
compiled Verilog-A model that ngspice has to load, and `simulate` allows neither.

**Wires.** The package declares no capacitance of wires, so `pex` and `simulate --parasitics` refuse it. The LEF file of the PDK has
values for the seven metals, but it does not say which condition they are for and has none for the gate. `build-pdk` does not read it.

**Generators.** The functions in `crates/pcell` draw an NMOS transistor without a tap, and via arrays. They refuse the PMOS
transistor, taps and guard rings, because the rules for the margins of active in the implant and the well are not in the package.
So `place-layout` can place an NMOS transistor with `--no-tap`, and refuses the other ones with the rules that are missing.
Their contacts can have no metal margin at the end of a line, which breaks a rule that nothing checks.

## What was tried

All of this was done with the revision above:

| What | Result |
| --- | --- |
| Import of the 84 standard cells | All, with no layer refused and no point off the grid |
| 1317 rectangles of pins in the LEF file | All lie wholly on the net with the name of their pin |
| `drc` on each cell | 83 pass. `sg13g2_fill_1` breaks `pSD.k` when it stands alone, and not between two other cells |
| `lvs` on each cell against the CDL and the SPICE netlist | The 79 cells with transistors match both, 1199 gate fingers in all |
| `lvs` on the four `sg13g2_fill` cells | Refused, because neither side has a device |
| `lvs` on `sg13g2_antennanp`, which has only diodes | Incomplete with two findings against the CDL netlist. The SPICE netlist does not define its diodes and is refused |
| `lvs` on a row of cells with fillers and a flip-flop | Matches. Leave fillers out of the netlist: `lvs` refuses an instance of an empty subcircuit |
| Damaged inverters | None matches |
| `drc` and `lvs` on three cells that were imported with `--layer-map` before `add-package` | The same as in a project that had the package from the start |
| `sg13g2_inv_4`, `sg13g2_nand2_2` and `sg13g2_ebufn_2` drawn as schematics | `lvs` matches. `probe` leads from each transistor to its fingers, and from each finger back |

No standard cell has a high-voltage transistor or uses a metal above Metal2, so only simple made-up shapes tried those.

The tests that do this need the PDK, so `cargo test` leaves them out. Run them with the folder of the PDK in
`SILICONCRAFT_IHP_PDK`:

```sh
cargo test -p siliconcraft-pdk --lib -- --ignored real::
cargo test -p siliconcraft-cli --test project -- --ignored ihp::
```

## Licence

The IHP Open PDK is under the Apache License 2.0. The package contains numbers and texts of it, so it has a copy of the PDK's
`LICENSE` and `AUTHORS`, and the other files say where they come from. Keep them if you pass the package on. The licence of
SiliconCraft does not cover it. SiliconCraft is not made or endorsed by IHP.
