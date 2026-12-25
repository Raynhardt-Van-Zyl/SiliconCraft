# Architecture

The design is in [DESIGN_SPEC.md](DESIGN_SPEC.md). This page maps it onto the code: which crate owns
what, what it depends on, and how much of it is still a stub.

## Status

Every crate in DESIGN_SPEC.md §5.2 exists. Functions awaiting implementation return
`Refusal::NotImplemented` and name their section in the design spec. The shared engine now connects
the design database, transaction history and project folders. The CLI uses the engine to create and
inspect projects and to draw schematics, and the MCP server lets an AI agent draw schematics and layouts
and compare them. The desktop app shows layouts in a window. The implemented features are listed in
[CAPABILITIES.md](CAPABILITIES.md).

The types are a starting point, not a contract. Change them in the PR that implements them, and say
why in the PR.

## Layers

```
apps:        desktop   web   cli   mcp
                 \      |     |    /
application:          engine ── commands ── plugins
                        │
engines:   schematic  layout  connectivity  pcell  drc  lvs  pex  spice  waveform
           synthesis  floorplan  placement  routing  timing  optimisation  rendering
                        │
data:          database ── storage ── formats ── netlist ── adapters
                        │
process:               pdk
                        │
foundation:   geometry ── spatial ── units ── refusal
```

Dependencies point down only. The engine is the one place that orchestrates the engineering crates;
the apps talk to the engine.

## Crate map

Stubs: functions that still return `Refusal::NotImplemented`. The first command in
[CONTRIBUTING.md](CONTRIBUTING.md#finding-work) lists them, one line for each.

| Crate | Spec | Milestone | Stubs | Depends on | Purpose |
| --- | --- | --- | --- | --- | --- |
| `refusal` | §3 | M0 | done | | The error every stub and every unsupported case returns |
| `units` | §7.1 | M0 | done | | Integer-nanometre lengths and SI quantities (ported from PCBCraft) |
| `geometry` | §7 | M0-M1 | done | | Exact polygons, paths and what they cover, transforms, Manhattan region booleans and sizing, trapezoid decomposition, triangulation, and splitting of contours that touch themselves |
| `spatial` | §7.3 | M1 | done | geometry | Balanced incremental bounds index with exact range and nearest queries |
| `pdk` | §8 | M2 | done | geometry, units | Installed package locks, layer maps with the conductor that a pin or label layer belongs to, and native rule, via, device and corner declarations, with the parameters a device needs, and the capacitance of wires. Builds a package for IHP SG13G2 from a downloaded copy of the public PDK. |
| `database` | §6 | M0 | done | geometry, pdk | Libraries, cells, views, instances, shapes, nets, ports, abstracts of cells, revisions, the record which instance a cell in a layout was placed for ([ADR 0010](docs/adr/0010-layout-of-an-instance.md)), with indexes that keep edits fast in large designs, copies that share what was not changed, and merging two designs that went on from a common one |
| `commands` | §14.2 | M0 | done | database, geometry, pdk | Commands that create, change and remove design objects, transactions, undo, redo, audit, and drafts of transactions that refer to their own new objects |
| `storage` | §12.3 | M0 | 4 | database, pdk | Project folders, deterministic saves that can be repeated after a failure, recovery, technology locks that can be added later, attributes for Git, copies of what a merge replaces, archives |
| `engine` | §5 | M0-M2 | done | everything below the apps | Project sessions, commands, events, transactional layer Boolean, alignment and grid snapping edits, layout snapshots, verified PDK binding when a project is made or later, native DRC, net and transistor extraction, comparison of a layout with a netlist, probing between schematic and layout ([ADR 0007](docs/adr/0007-cross-probing.md)), placing the layout of schematic instances ([ADR 0010](docs/adr/0010-layout-of-an-instance.md)), the wires of a layout as capacitors of its schematic ([ADR 0009](docs/adr/0009-parasitic-extraction.md)), GDSII, OASIS and LEF import and export, schematic edits, ERC and netlists, merging the designs of two Git branches, and simulation of a drawn cell with ngspice, with or without its wires, which the browser build leaves out |
| `formats` | §12.1 | M1 | 2 | database, geometry, pdk | GDSII import and export of boundaries, wires, labels and hierarchy, with import of padded files and of boundaries that touch themselves. OASIS import and export of the same layouts. LEF import and export of cell abstracts. DEF is planned. |
| `layout` | §4.2, §7.3 | M1 | 3 | database, geometry, pdk, spatial | Hierarchical layer queries and booleans, authored and placed spatial snapshots, groups of placed shapes for drawing, alignment, grid snapping, off-grid checks and measuring. Via stacks and matching are planned. |
| `rendering` | §13 | M1 | done | database, geometry, layout, pdk | Pictures of placed layouts with an exact level of detail, picking through the hierarchy, facts about a shape, and the state of a viewer, all without an interface library. Also a display camera, default layer styles and exact Manhattan triangles. Schematics are planned. |
| `netlist` | §12.2 | M2 | done | | SPICE and CDL netlist parsing, writing and flattening, with sources, models, global nets and analyses, exact parameter expressions, SPICE numbers. It says which names are the ground for every other crate. |
| `schematic` | §4.1 | M2 | done | database, geometry, netlist, pdk | Stored form of schematics and symbols, exact nets, junctions, the rules for edits, symbols of cells and PDK devices, ERC and hierarchical netlisting, with the way back from a name in the netlist to the drawing |
| `connectivity` | §6.2 | M2 | 1 | database, geometry, netlist, pdk | Nets extracted through the placed hierarchy, with their geometry, shorts and opens, named by labels on the conductor or on a label layer of it, with names compared as in a netlist, and with a layer cut under another if the caller asks. Incremental updates are planned. |
| `pcell` | §9 | M2 | 3 | database, drc, geometry, pdk | MOS transistors, via arrays and guard rings drawn from the declared rules and checked against them by native DRC, with cell names that stand for the contents. Resistors, capacitors and scripted generators are planned. |
| `waveform` | §4.3 | M3 | 1 | | ngspice raw files, four-state VCD, measurements, derived signals, comma-separated values, run comparison and display decimation. FST is planned. |
| `adapters` | §15 | M3 | 6 | netlist, waveform | Finds ngspice and KLayout and runs simulations and DRC decks as separate processes, with a record of each run. KLayout LVS, Netgen, Magic, Yosys, OpenROAD and OpenSTA are planned. |
| `drc` | §4.4 | M3 | 1 | database, geometry, layout, pdk | Native width, spacing, enclosure, extension, area and density checks, the one implementation of what a declared rule means, rule coverage and report comparison. Antenna checks are planned. |
| `lvs` | §4.4 | M3-M5 | done | database, geometry, spatial, netlist, pdk, layout, connectivity | MOS transistors extracted from a layout, with everything that was not understood. Comparison of netlists, with parameterised hierarchies on either side and a checked mapping of devices and nets, groups that belong together before any choice, and reduction of parallel and series devices. Other kinds of devices are planned. |
| `pex` | §4.4, §12.1 | M3-M5 | done | database, geometry, layout, netlist, pdk, connectivity, units | Capacitance of the wires of a layout to the substrate, by net. SPEF reading and writing, back-annotation of a netlist with parasitics. Resistance and coupling are planned. |
| `spice` | §10 | M3-M5 | 7 | netlist, waveform | Analyses and the native simulator |
| `optimisation` | §4.3, §11.2 | M5 | done | | Full-factorial sweeps, seeded search against objectives and constraints, Monte Carlo seeds and Pareto fronts over a caller's evaluation |
| `synthesis` | §4.5 | M6 | 7 | | Verilog, synthesis, Liberty, mapping |
| `floorplan` | §11.1 | M6 | 3 | geometry, pdk, synthesis, database | Die, rows, IO, power grid |
| `placement` | §11.1 | M6 | 5 | geometry, floorplan, synthesis | Global, legal and detailed placement, clock trees |
| `routing` | §11.1 | M2-M6 | 4 | geometry, pdk, database, synthesis, placement, floorplan | Analog routes, global and detailed routing |
| `timing` | §11.1 | M6 | 3 | synthesis, pex | Static timing analysis |
| `plugins` | §14.2 | M7 | 3 | | Plugin manifests and permissions |
| `apps/cli` | §19 | M0-M1 | done | engine, geometry, storage, formats, drc, lvs, netlist, pdk, adapters | Project creation, adding a PDK package to a project that has none, merging the designs of two Git branches, library creation, inspection, shape listing, grid checks and snapping, hierarchical GDSII and OASIS import and export, LEF abstracts, native DRC, nets with shorts and opens, comparison of a layout with a netlist, probing between schematic and layout, placing the layout of schematic instances, the capacitance of wires, drawing, checking, netlisting and simulating schematics, and building a package from a public PDK. |
| `apps/mcp` | §14 | M2 | done | engine, commands, database, geometry, layout, lvs, netlist, pdk | `siliconcraft-mcp`: one project's inspection, layout and schematic edits, native DRC, ERC, nets and LVS, and GDSII and netlist export as tools for AI agents over stdio |
| `apps/desktop` | §13 | M1 | done | engine, geometry, rendering | `siliconcraft`: a window that shows layouts, and pictures of them without a window ([ADR 0004](docs/adr/0004-desktop-interface.md)). The other workspaces are planned. |
| `apps/web` | §13.3 | M1 | 1 | engine, rendering | Browser build |

54 stubs in all. The `Cargo.toml` lint `unused_dependencies = "allow"` exists because the
dependency graph above is declared before code uses it; set it back to `warn` once the crates are
implemented.

## Where the Tangency Labs projects come in

Each crate's header names what it reuses. In short (DESIGN_SPEC.md §5.4):

- **Ported from PCBCraft, with attribution:** `units` (done); the designs of `commands` and the
  `storage` crash-safe save (done, no code copied); planned for `engine`. The camera in `rendering`
  and the model in `schematic` are SiliconCraft's own.
- **Ported from SolidCraft, with attribution:** the protocol part of `apps/mcp`, from
  `solidcraft-mcp-server` (done).
- **Git dependencies on SolidCraft's shared crates:** UI kit, theme, text and viewport crates for
  `apps/desktop` and `apps/web`, where plain egui takes their place for now
  ([ADR 0004](docs/adr/0004-desktop-interface.md)); `craft-script` for scripted PCells; `craft-plugin`
  for `plugins`.
- **Not used:** `solidcraft-look` (brand-licensed icon artwork), and solidcore for 2D layout geometry,
  which needs exact integer booleans rather than a B-rep kernel.
