# SiliconCraft

## Software Design Specification

**Version:** 0.2.0\
**Date:** 10 December 2026\
**Status:** Proposed architecture; the repository holds its architectural skeleton (ARCHITECTURE.md)\
**Project type:** Community-driven open-source engineering software\
**Implementation language:** Rust\
**Proposed licence:** MIT OR Apache-2.0

---

# 1. Project overview

## 1.1 Vision

SiliconCraft is a free, open-source, cross-platform electronic design automation (EDA) platform for the design, simulation, verification and physical implementation of integrated circuits.

The project aims to provide a modern alternative to proprietary semiconductor engineering software, including:

- Cadence Virtuoso
- Cadence Spectre
- Cadence Innovus
- Synopsys Custom Compiler
- Synopsys Design Compiler
- Synopsys IC Compiler II
- Synopsys PrimeTime
- Siemens Calibre

SiliconCraft shall progressively implement the capabilities required to design actual manufacturable silicon, from individual transistors to complete mixed-signal systems-on-chip.

## 1.2 Mission

Make semiconductor design accessible to anyone with a computer, engineering knowledge and access to a suitable manufacturing process.

All core engineering functionality shall remain freely available without commercial licensing fees, mandatory subscriptions, proprietary cloud dependencies or artificial feature restrictions.

## 1.3 Design inspiration

SiliconCraft shall follow the architectural philosophies demonstrated by:

- SolidCraft — native Rust mechanical CAD.
- PCBCraft — native Rust PCB design.
- KiCad — accessible open-source electronics engineering.
- KLayout — semiconductor physical layout and verification.
- OpenROAD — open-source digital physical implementation.

SiliconCraft reuses code from PCBCraft, SolidCraft and solidcore under their licences wherever it fits (§5.4), and records every use in ATTRIBUTION.md.

SiliconCraft is an independent project and does not imply official affiliation with Tangency Labs.

---

# 2. Project objectives

## 2.1 Primary objectives

| ID      | Objective                                                                      |
| ------- | ------------------------------------------------------------------------------ |
| OBJ-001 | Provide a complete open-source semiconductor design environment.               |
| OBJ-002 | Develop a native, memory-safe Rust engineering core.                           |
| OBJ-003 | Support actual fabrication through documented semiconductor processes.         |
| OBJ-004 | Enable desktop, browser and headless design workflows.                         |
| OBJ-005 | Allow humans and AI agents to collaborate on a common design.                  |
| OBJ-006 | Provide deterministic, reproducible engineering operations.                    |
| OBJ-007 | Maintain compatibility with established semiconductor file formats.            |
| OBJ-008 | Support analog, digital and mixed-signal IC development.                       |
| OBJ-009 | Validate engineering algorithms against independent reference implementations. |
| OBJ-010 | Progressively reduce dependence on non-Rust engineering engines.               |

## 2.2 Non-objectives

The initial project shall not attempt to:

- Immediately replace every Cadence or Synopsys product.
- Support proprietary advanced-node PDKs without appropriate access.
- Claim foundry-certified signoff before qualification.
- Develop proprietary semiconductor manufacturing processes.
- Require a cloud-hosted environment.
- Prioritise AI-generated feature quantity over engineering correctness.

---

# 3. Design principles

1. **Rust first:** Core engineering functionality shall be implemented in Rust wherever practical.
2. **Engine first:** The graphical interface shall be independent of the engineering engine.
3. **One design model:** Desktop, web, CLI and MCP shall operate on the same underlying representation.
4. **Correctness first:** Engineering correctness takes precedence over performance and visual appearance.
5. **Local first:** Users shall retain ownership and control of their designs.
6. **Open interoperability:** Standard engineering file formats shall be supported.
7. **Deterministic operations:** Identical inputs, versions and settings shall produce equivalent engineering outputs.
8. **Incremental development:** Every release shall provide measurable, testable functionality.
9. **Independent verification:** Native algorithms shall be compared against trusted reference tools.
10. **AI accessibility:** Engineering operations shall be exposed through structured, documented interfaces.
11. **Transparent limitations:** Unsupported functionality shall never silently produce apparently valid engineering results.

---

# 4. Functional scope

## 4.1 Schematic design

The schematic environment shall support:

- Transistor-level schematic capture.
- Hierarchical circuit design.
- MOSFETs, BJTs, diodes and passive components.
- Parameterised device instances.
- Electrical nets and buses.
- Power and ground networks.
- Custom schematic symbols.
- Reusable circuit blocks.
- Electrical rule checking.
- SPICE and CDL netlist generation.
- Bidirectional schematic and layout cross-probing.

## 4.2 Physical silicon layout

The physical layout editor shall support:

- Hierarchical cells and cell instances.
- Polygon, rectangle and path editing.
- Semiconductor process layer management.
- Transistor generation.
- Contacts and vias.
- Metal interconnect routing.
- Boolean geometry operations.
- Cell arrays.
- Grid snapping.
- Rotation, mirroring and alignment.
- Layout connectivity extraction.
- Schematic-driven layout.
- Parametric cells.
- GDSII and OASIS interoperability.

Advanced functionality shall include matching constraints, common-centroid placement, guard rings, shielding and symmetrical routing.

## 4.3 Circuit simulation

The simulation environment shall progressively implement:

- DC operating point analysis.
- DC parameter sweeps.
- AC frequency response.
- Transient simulation.
- Noise analysis.
- Temperature variation.
- Process corners.
- Monte Carlo analysis.
- Device mismatch analysis.
- Parameter optimisation.
- Post-layout simulation.

A native waveform viewer shall provide interactive signal inspection, measurement cursors, derived signals and comparison between simulation runs.

## 4.4 Physical verification

SiliconCraft shall provide:

- Design rule checking (DRC).
- Electrical rule checking (ERC).
- Layout versus schematic verification (LVS).
- Parasitic extraction (PEX).
- Antenna rule checking.
- Density verification.
- Connectivity verification.
- Electromigration analysis.
- Power integrity analysis.

Verification coverage shall be explicitly reported per PDK and rule set.

## 4.5 Digital semiconductor design

The long-term digital design environment shall support:

- Verilog and SystemVerilog import.
- Register-transfer-level simulation.
- Logic synthesis.
- Technology mapping.
- Standard-cell libraries.
- Floorplanning.
- Power distribution network generation.
- Standard-cell placement.
- Clock tree synthesis.
- Global routing.
- Detailed routing.
- Static timing analysis.
- Timing closure.
- Formal equivalence checking.
- Physical implementation optimisation.

## 4.6 Mixed-signal design

Analog and digital design workflows shall share a common project model.

The application shall support hierarchical integration of:

- Analog front ends.
- Digital controllers.
- ADCs and DACs.
- Oscillators.
- Memory blocks.
- Reusable semiconductor IP.
- Complete mixed-signal systems-on-chip.

---

# 5. System architecture

SiliconCraft shall use a modular Cargo workspace.

The engineering engine shall be independent of all user-interface frameworks. Desktop, browser, CLI and MCP applications shall act as clients of the engine.

## 5.1 Architectural layers

| Layer               | Responsibility                                                |
| ------------------- | ------------------------------------------------------------- |
| Presentation        | Desktop GUI, browser GUI and visualisation                    |
| Automation          | CLI, scripting and MCP                                        |
| Application         | Commands, transactions and workflow orchestration             |
| Design database     | Cells, instances, connectivity and constraints                |
| Engineering engines | Geometry, simulation, verification and digital implementation |
| Process abstraction | PDKs, manufacturing rules and device definitions              |
| Interoperability    | Import, export and external tool adapters                     |
| Persistence         | Project storage, revision history and recovery                |

## 5.2 Repository structure

```
siliconcraft/
├── apps/
│   ├── desktop/
│   ├── web/
│   ├── cli/
│   └── mcp/
├── crates/
│   ├── engine/
│   ├── database/
│   ├── commands/
│   ├── geometry/
│   ├── spatial/
│   ├── units/
│   ├── schematic/
│   ├── layout/
│   ├── connectivity/
│   ├── pdk/
│   ├── pcell/
│   ├── drc/
│   ├── lvs/
│   ├── pex/
│   ├── spice/
│   ├── waveform/
│   ├── netlist/
│   ├── synthesis/
│   ├── floorplan/
│   ├── placement/
│   ├── routing/
│   ├── timing/
│   ├── optimisation/
│   ├── formats/
│   ├── storage/
│   ├── rendering/
│   ├── adapters/
│   └── plugins/
├── pdks/
├── examples/
├── fixtures/
├── benchmarks/
├── tests/
├── docs/
└── scripts/
```

Every crate above exists from the start as an architectural skeleton: its proposed types, and functions that return `Refusal::NotImplemented` naming their spec section, so contributors can see the whole design and pick up any piece. Stub crates and placeholder implementations shall not count as completed capabilities. One foundation crate not listed above also exists: `refusal`, the shared not-implemented and unsupported error.

## 5.3 Proposed technology stack

| Component              | Technology candidate                   |
| ---------------------- | -------------------------------------- |
| Core implementation    | Rust                                   |
| Build system           | Cargo workspace                        |
| Desktop interface      | SolidCraft's shared UI kit on egui / eframe |
| GPU rendering          | SolidCraft's shared viewport crates on wgpu |
| Embedded scripting     | craft-script (sandboxed Rhai), for scripted PCells |
| Window management      | winit                                  |
| Browser runtime        | WebAssembly                            |
| Serialization          | Serde                                  |
| Parallel processing    | Rayon                                  |
| Asynchronous I/O       | Tokio, where appropriate               |
| Spatial indexing       | R-tree or equivalent spatial structure |
| Testing                | Rust test framework, proptest          |
| Fuzz testing           | cargo-fuzz                             |
| Performance testing    | Criterion                              |
| Automation             | MCP (ported from solidcraft-mcp-server) and structured CLI |
| Continuous integration | GitHub Actions                         |

Dependencies shall be selected following technical, maintenance and licensing reviews.

## 5.4 Reuse of the Tangency Labs Craft projects

SiliconCraft builds on PCBCraft, SolidCraft and solidcore wherever their code fits an IC design tool. It reuses them in three ways:

- **Git dependency, unmodified, pinned by revision.** This is how PCBCraft uses SolidCraft. Use it for crates that SolidCraft designed to be shared between apps.
- **Port (copy and adapt).** Use it where the code is right, but it sits inside another app's crate. Each ported file names its source file and revision in a header comment.
- **Follow the design without copying code.** Use it where the problem is different enough that copied code would not fit.

| SiliconCraft need | Source | Mode |
| ----------------- | ------ | ---- |
| Integer-nanometre lengths and SI quantities | PCBCraft `pcbcraft-units` | Ported (done: `crates/units`) |
| Commands, transactions, undo and sessions | PCBCraft `pcbcraft-engine` (command API, edits, session) | Port |
| Project folders, atomic saves and recovery | PCBCraft `pcbcraft-storage` | Port |
| Schematic model: sheets, wires, nets, labels, hierarchy, ERC, netlisting | PCBCraft `pcbcraft-engine` schematic modules | Port |
| 2D canvas camera and navigation | PCBCraft `crates/app` canvas camera | Port |
| UI kit, theme, interface text, UI registry | SolidCraft `solidcraft-ui-kit`, `-theme`, `-ui-text`, `-ui-registry` | Git dependency |
| GPU viewport | SolidCraft `solidcraft-viewport`, `-viewport-gpu`, `-viewport-egui` | Git dependency |
| MCP server machinery | SolidCraft `solidcraft-mcp-server` | Ported (done: `apps/mcp/src/protocol`) |
| Local control channel, for an agent to work in an open desktop app | SolidCraft `solidcraft-control` | Undecided |
| Scripted PCells | SolidCraft `craft-script` (sandboxed Rhai) | Git dependency |
| Plugin contracts and permissions | SolidCraft `craft-plugin` | Git dependency |
| Agent chat panel | PCBCraft `craft-agents` | Git dependency |
| Workspace conventions, licence rules, contributor rules | PCBCraft `Cargo.toml`, `deny.toml`, `clippy.toml`, `rustfmt.toml`, `AGENTS.md` | Adopted (done) |
| 3D die, package and process cross-section views, STEP export | solidcore | Candidate, M5 or later |

The MCP server machinery was planned as a git dependency. SolidCraft's repository is 1.9 GB and needs Rust 1.98, while SiliconCraft promises Rust 1.95, and only the part that serves tools over standard input and output is needed. That part is ported instead.

For the same two reasons the desktop app starts with plain egui instead of the UI kit and the viewport crates: [ADR 0004](docs/adr/0004-desktop-interface.md) says why and what a switch would touch.

The following are not reused:

- **2D layout geometry.** PCBCraft's `pcbcraft-geometry` is floating-point planar geometry backed by solidcore's B-rep kernel. IC layout needs exact integer booleans (§7), so SiliconCraft's geometry kernel is native.
- **`solidcraft-look` and all Craft branding.** Its interface icon artwork, and the SolidCraft and PCBCraft names, logos and app icons, are under the SolidCraft Brand Licence. SiliconCraft installs its own icon set into the UI kit, which ships no artwork of its own.

Constraints that come with this reuse:

- **Licence revision.** Pin SolidCraft at a revision where the UI kit and theme are MIT OR Apache-2.0. Older revisions, including the one PCBCraft pins today, had them under the "SolidCraft Brand and Interface" licence.
- **Vendored egui.** SolidCraft vendors a patched egui. A `[patch]` section does not propagate from a git dependency, so a crate that depends on SolidCraft's UI crates has to carry the same patches in SiliconCraft's own `Cargo.toml`, as PCBCraft does.
- **solidcore's licence.** solidcore is Apache-2.0 only, as a port of NVIDIA's USD BRep. Distributing it requires carrying its NOTICE.

---

# 6. Core design database

The design database shall be the authoritative representation of all authored engineering data.

## 6.1 Primary entities

- Project
- Technology
- Library
- Cell
- CellView
- Instance
- Device
- Terminal
- Port
- Net
- Layer
- Shape
- Polygon
- Via
- Constraint
- VerificationResult
- SimulationConfiguration
- SimulationResult

Every persistent entity shall have a stable identifier.

A cell may contain schematic, physical layout, behavioural, extracted-netlist and abstract views.

## 6.2 Database requirements

| ID     | Requirement                                                         |
| ------ | ------------------------------------------------------------------- |
| DB-001 | Support hierarchical designs without unnecessary flattening.        |
| DB-002 | Maintain stable object identifiers across save and load operations. |
| DB-003 | Support transactional modifications.                                |
| DB-004 | Support undo and redo.                                              |
| DB-005 | Prevent dangling references.                                        |
| DB-006 | Support incremental connectivity updates.                           |
| DB-007 | Separate authored design data from derived engineering results.     |
| DB-008 | Track project schema versions.                                      |
| DB-009 | Support deterministic serialisation.                                |
| DB-010 | Invalidate derived results whenever relevant design inputs change.  |

Physical connectivity extracted from geometry and intended schematic connectivity shall remain separate representations until verified.

Verification results shall always reference the design revision and PDK version against which they were generated.

---

# 7. Native geometry kernel

The geometry kernel is a foundational component of SiliconCraft.

Unlike mechanical CAD, the primary semiconductor design representation is layered, hierarchical two-dimensional geometry.

## 7.1 Coordinate representation

Physical geometry shall use integer database units with explicitly defined physical scaling.

Requirements:

- Exact integer coordinate representation.
- Checked arithmetic and overflow protection.
- Configurable database resolution.
- Explicit unit conversion.
- Manufacturing grid validation.
- Deterministic transformations.
- No floating-point rounding errors in stored manufacturing geometry.

Floating-point calculations may be used for visualisation and algorithms where their error bounds are understood.

## 7.2 Geometry operations

The kernel shall implement:

- Polygon union.
- Polygon intersection.
- Polygon difference.
- Exclusive OR.
- Polygon offsetting.
- Edge intersection.
- Minimum distance measurement.
- Containment testing.
- Area calculation.
- Bounding boxes.
- Geometry decomposition.
- Spatial queries.
- Hierarchical transformations.

Manhattan geometry shall be prioritised initially, followed by 45-degree and arbitrary-angle polygons.

## 7.3 Performance requirements

The kernel shall support:

- Incremental spatial indexing.
- Hierarchical geometry queries.
- Parallelisable rule evaluation.
- Viewport-based rendering.
- Memory-efficient cell reuse.
- Large-layout processing without mandatory full-chip flattening.

Geometry correctness shall be validated against reference implementations and mathematical invariants.

---

# 8. Process Design Kit architecture

SiliconCraft shall support multiple manufacturing processes through a technology-independent PDK abstraction.

## 8.1 Initial target processes

| PDK        | Process           | Priority                  |
| ---------- | ----------------- | ------------------------- |
| IHP SG13G2 | 130nm SiGe BiCMOS | Initial reference process |
| SKY130     | 130nm CMOS        | Second process            |
| GF180MCU   | 180nm CMOS        | Third process             |

The initial reference PDK may be changed following investigation of rule coverage, fabrication access and integration complexity.

## 8.2 PDK contents

A technology package shall describe:

- Process metadata and version.
- Physical layer definitions.
- GDSII layer and datatype mappings.
- Device definitions.
- Manufacturing grids.
- Transistor parameters.
- SPICE models.
- Process corners.
- Design rules.
- Via and contact definitions.
- Standard-cell libraries.
- Parasitic extraction rules.
- Parametric device generators.
- External verification tool configurations.

## 8.3 PDK management

PDKs shall be independently versioned and installed.

Projects shall record exact PDK versions and content hashes to enable reproducible verification.

Licensing restrictions shall be respected. Restricted foundry information shall never be committed to public repositories or exposed to external AI services without authorisation.

The presence of a PDK shall not automatically imply production-qualified support.

---

# 9. Parametric cell engine

The parametric cell engine shall generate semiconductor structures from validated engineering parameters.

Initial device generators shall include:

- NMOS transistors.
- PMOS transistors.
- Resistors.
- Capacitors.
- Contacts.
- Via arrays.
- Guard rings.

MOSFET parameters shall include width, length, number of fingers, multiplicity, terminal configuration and optional bulk contacts.

Generated cells shall be deterministic, versioned and independently verifiable.

Changing device parameters shall update associated views through explicit transactions rather than silently modifying unrelated geometry.

---

# 10. Simulation architecture

SiliconCraft shall initially integrate established open-source simulation engines.

A native Rust simulation engine shall be developed incrementally.

## 10.1 Native simulation components

- SPICE netlist parser.
- Modified nodal analysis.
- Sparse matrix representation.
- Linear system solver.
- Nonlinear Newton-Raphson solver.
- Numerical integration.
- Adaptive time stepping.
- Device model interface.
- Semiconductor compact models.
- Convergence diagnostics.

## 10.2 Verification

Simulation results shall be compared against ngspice or other suitable reference engines using documented numerical tolerances.

Simulation failures, unsupported device models and convergence problems shall be explicitly surfaced.

A native solver shall not be presented as PDK-compatible until its required device models and analysis modes have been validated.

---

# 11. Digital physical design architecture

The digital implementation engine shall progressively provide an RTL-to-GDSII workflow.

## 11.1 Processing stages

1. RTL parsing and elaboration.
2. Logic synthesis.
3. Technology mapping.
4. Netlist generation.
5. Floorplan construction.
6. Power network generation.
7. Global placement.
8. Detailed placement.
9. Clock tree synthesis.
10. Global routing.
11. Detailed routing.
12. Parasitic extraction.
13. Static timing analysis.
14. Timing optimisation.
15. Physical verification.
16. GDSII generation.

## 11.2 Optimisation objectives

The digital implementation engine shall consider:

- Power consumption.
- Timing performance.
- Silicon area.
- Routing congestion.
- Clock skew.
- Signal integrity.
- Manufacturability.

This shall be treated as a separate major development programme rather than a prerequisite for the initial analog IC design release.

---

# 12. File formats and interoperability

## 12.1 Physical design formats

| Format | Purpose                          |
| ------ | -------------------------------- |
| GDSII  | Manufacturing geometry           |
| OASIS  | Hierarchical layout data         |
| LEF    | Technology and cell abstractions |
| DEF    | Physical implementation          |
| SPEF   | Extracted parasitics             |

## 12.2 Logical and simulation formats

| Format        | Purpose                               |
| ------------- | ------------------------------------- |
| SPICE         | Circuit simulation                    |
| CDL           | Transistor-level connectivity         |
| Verilog       | Digital hardware description          |
| SystemVerilog | Extended hardware description         |
| Liberty       | Standard-cell timing and power models |
| SDC           | Timing constraints                    |
| VCD / FST     | Digital waveforms                     |

Importers shall report unsupported constructs and preserve original information wherever possible.

Unknown or unsupported data shall never be silently discarded during a purported lossless conversion.

## 12.3 Native project format

SiliconCraft shall use a documented, versioned, Git-friendly project structure.

```
amplifier/
├── project.toml
├── technology.lock
├── libraries/
├── schematics/
├── layouts/
├── testbenches/
├── constraints/
└── verification/
```

Human-authored design data shall be separated from generated outputs and simulation caches.

A portable project archive shall also be supported.

---

# 13. User interface

The desktop interface shall provide a consistent engineering workspace with configurable panels and keyboard shortcuts.

## 13.1 Workspaces

- Project manager
- Schematic editor
- Layout editor
- Device and library editor
- Simulation configuration
- Waveform viewer
- Physical verification
- Digital implementation
- Timing analysis
- Manufacturing export

## 13.2 Layout editor functionality

The layout workspace shall provide:

- Hierarchical project navigator.
- Process layer visibility and selection.
- GPU-accelerated design viewport.
- Context-sensitive editing tools.
- Object property inspector.
- Net highlighting.
- Measurement tools.
- Verification markers.
- Schematic cross-probing.
- Optional AI assistant panel.

The application shall remain fully usable without an AI assistant.

## 13.3 Platform support

- Linux
- Windows
- macOS
- WebAssembly-compatible browsers

Browser functionality may initially be limited to editing, inspection and native WebAssembly-compatible engineering operations. External simulation and verification tools shall require an explicitly configured execution environment.

---

# 14. AI and MCP integration

AI integration shall be a first-class architectural capability, not a requirement for normal operation.

## 14.1 MCP capabilities

The application shall expose structured tools for:

- Project inspection.
- Cell and instance management.
- Schematic editing.
- Geometry creation and modification.
- Device parameter configuration.
- Connectivity queries.
- Constraint management.
- Simulation execution.
- Verification execution.
- Engineering result retrieval.
- Manufacturing file generation.

Example tool names:

```
project.inspect
library.list_cells
schematic.create_device
schematic.connect_terminals
layout.create_shape
layout.place_pcell
layout.route_net
layout.measure_distance
simulation.run
verification.run_drc
verification.run_lvs
verification.get_coverage
export.write_gds
```

## 14.2 Agent safety and reliability

All AI modifications shall use the same validated command infrastructure as human modifications.

The system shall support:

- Read-only and editing permission levels.
- Authenticated local connections.
- Explicit transaction boundaries.
- Previewable changes.
- Undo and redo.
- Concurrent modification detection.
- Revision-aware simulation and verification.
- Auditable command history.
- Restricted filesystem access.

AI agents shall not be permitted to mark a design as verified without executing the applicable verification processes.

External command execution and transmission of project data shall require appropriate permissions.

---

# 15. External engineering tool integration

SiliconCraft shall initially use established open-source tools to accelerate functional development and provide independent engineering references.

| Function                   | Initial integration      | Long-term objective         |
| -------------------------- | ------------------------ | --------------------------- |
| Simulation                 | ngspice                  | Native Rust simulator       |
| DRC                        | KLayout                  | Native Rust DRC             |
| LVS                        | KLayout / Netgen         | Native Rust LVS             |
| Parasitic extraction       | Magic / compatible tools | Native Rust PEX             |
| Synthesis                  | Yosys                    | Native Rust synthesis       |
| Digital implementation     | OpenROAD                 | Native Rust physical design |
| Static timing analysis     | OpenSTA                  | Native Rust timing analysis |
| Digital flow orchestration | LibreLane                | Native workflow engine      |

Integrations shall use well-defined adapter interfaces.

External tools shall be version-pinned where reproducibility is required. Their inputs, outputs, diagnostics and execution environments shall be recorded.

Replacing an external engine shall require demonstrated engineering equivalence for the supported feature set.

---

# 16. Verification and quality assurance

Engineering validation shall be considered a core deliverable.

## 16.1 Testing strategy

| Test category        | Purpose                                     |
| -------------------- | ------------------------------------------- |
| Unit testing         | Validate individual algorithms              |
| Property testing     | Validate mathematical invariants            |
| Differential testing | Compare against independent implementations |
| Fuzz testing         | Discover parser and geometry failures       |
| Regression testing   | Prevent previously resolved defects         |
| Integration testing  | Validate complete engineering workflows     |
| GUI testing          | Validate user-facing functionality          |
| Performance testing  | Track runtime and memory regressions        |
| Fabrication testing  | Validate actual manufactured silicon        |

## 16.2 Reference design suite

The project shall maintain reproducible reference designs, including:

1. Individual NMOS and PMOS devices.
2. CMOS inverter.
3. NAND and NOR gates.
4. Ring oscillator.
5. Current mirror.
6. Differential amplifier.
7. Operational amplifier.
8. SRAM cell.
9. Binary counter.
10. Small processor or controller.
11. Mixed-signal demonstration chip.

Each reference design shall contain applicable schematics, layouts, testbenches, verification reports and expected results.

## 16.3 Verification states

The application shall distinguish between:

- Not verified.
- Verification pending.
- Verification failed.
- Verification passed within documented coverage.
- Verification stale.
- Unsupported verification.
- Independently verified.

A successful partial rule check shall never be represented as complete manufacturing signoff.

---

# 17. Performance objectives

Initial performance targets shall be treated as engineering goals and validated on documented reference hardware.

| Metric                           | Proposed target                                                 |
| -------------------------------- | --------------------------------------------------------------- |
| Interactive viewport             | 60 FPS under representative workloads                           |
| Basic editing response           | Below 100 ms                                                    |
| Large-layout viewing             | At least 1 million visible or hierarchically represented shapes |
| Native project recovery          | Recover the latest committed transaction                        |
| Deterministic engineering output | Equivalent results from identical pinned inputs                 |
| Parallel verification            | Scalable across available CPU cores where practical             |

Performance benchmarks shall specify layout complexity, hardware configuration, hierarchy and algorithm coverage.

Correctness shall not be sacrificed to achieve benchmark targets.

---

# 18. Development roadmap

## Milestone M0 — Engineering foundations

- Establish Cargo workspace and dependency policies.
- Implement integer geometry units.
- Implement stable object identifiers.
- Implement design database.
- Implement transactional commands.
- Implement project storage.
- Establish automated testing and CI.
- Publish architecture documentation.

**Exit criterion:** A headless project can be created, modified, saved, reopened and tested deterministically.

## Milestone M1 — Physical layout editor

- Hierarchical layout model.
- GDSII import and export.
- GPU-accelerated viewport.
- Geometry editing.
- Layer visibility.
- Selection and transformation.
- Measurement tools.
- Undo and redo.

**Exit criterion:** A real GDSII layout can be imported, edited and exported with independently verified geometry.

## Milestone M2 — Custom IC design

- First PDK integration.
- Schematic editor.
- Device library.
- MOSFET parametric cells.
- Netlist generation.
- Layout connectivity.
- Schematic-to-layout cross-probing.
- Initial MCP integration.

**Exit criterion:** A CMOS inverter can be designed from an empty project using schematic and layout editors.

## Milestone M3 — Analog verification

- ngspice integration.
- Native waveform viewer.
- Reference DRC integration.
- Reference LVS integration.
- Parasitic extraction integration.
- Process corner management.
- Native basic geometry-based DRC.

**Exit criterion:** The CMOS inverter passes the applicable independent DRC and LVS checks and produces expected pre-layout and post-layout simulation results.

## Milestone M4 — First silicon

- Create a reference demonstration chip.
- Implement pad and manufacturing requirements.
- Generate final fabrication files.
- Execute fabrication-provider prechecks.
- Independently review the design.
- Submit a fabrication run.
- Electrically characterise manufactured devices.

**Exit criterion:** A physical chip designed using SiliconCraft operates within its documented engineering acceptance criteria.

## Milestone M5 — Advanced analog design

- Native simulation development.
- Native LVS and parasitic extraction.
- Advanced layout constraints.
- Matching and symmetry tools.
- Analog design optimisation.
- Additional PDK integrations.

**Exit criterion:** Multiple nontrivial analog circuits are independently verified using documented workflows.

## Milestone M6 — Digital ASIC design

- RTL import.
- Synthesis integration.
- Standard-cell library management.
- Floorplanning.
- Placement and routing integration.
- Static timing analysis.
- Digital design visualisation.

**Exit criterion:** A digital reference design completes an independently checked RTL-to-GDSII workflow.

## Milestone M7 — Unified silicon engineering platform

- Progressive native digital engines.
- Mixed-signal design.
- Advanced optimisation.
- Expanded manufacturing process support.
- Distributed computation where appropriate.
- Reusable semiconductor IP libraries.

**Exit criterion:** Complete, independently verified mixed-signal semiconductor design workflows.

---

# 19. Minimum viable product

The first useful SiliconCraft release shall focus on custom transistor-level IC design rather than complete digital ASIC automation.

## MVP functionality

- Native Rust design database.
- Native geometry kernel.
- Desktop physical layout editor.
- Schematic editor.
- One supported open PDK.
- Basic transistor parametric cells.
- GDSII import and export.
- SPICE netlist generation.
- External circuit simulation.
- Waveform viewer.
- Independent DRC and LVS integration.
- Headless CLI.
- MCP automation.
- Automated reference design tests.

## MVP demonstration

A user shall be able to:

1. Create a new project.
2. Select a manufacturing process.
3. Draw a CMOS inverter schematic.
4. Configure transistor dimensions.
5. Simulate the circuit.
6. Generate and place transistor layouts.
7. Route electrical connections.
8. Run physical verification.
9. Compare extracted connectivity against the schematic.
10. Export a GDSII file.
11. Reproduce the entire workflow through headless commands.

The project shall not advertise an MVP feature as complete until its acceptance tests are implemented and passing.

---

# 20. Open-source governance

SiliconCraft shall remain a community-driven project.

## 20.1 Licensing

The proposed core licence is MIT OR Apache-2.0.

Dependencies, imported libraries, reference designs and PDKs may have separate licensing requirements.

Incompatible implementation code shall not be incorporated into the permissively licensed core. External tools may be integrated subject to their applicable licences and distribution requirements.

Contributors, human or AI, shall not read, copy or port the source of GPL, LGPL or AGPL EDA tools (for example KLayout or OpenSTA). Public format specifications, published literature and black-box runs of those tools are allowed. This rule is adopted from PCBCraft and enforced by AGENTS.md and `cargo deny`.

## 20.2 Contribution requirements

Every contribution shall:

- Identify its engineering purpose.
- Include relevant tests.
- Document architectural changes.
- Respect dependency and source-code licensing.
- Disclose known limitations.
- Avoid introducing unnecessary dependencies.
- Pass continuous integration.
- Receive appropriate engineering review.

AI-generated contributions shall be held to the same standards as human-generated contributions.

## 20.3 Project governance documents

The repository shall maintain:

- README.md
- VISION.md
- DESIGN_SPEC.md
- ARCHITECTURE.md
- ROADMAP.md
- CAPABILITIES.md
- CONTRIBUTING.md
- AGENTS.md
- VERIFICATION.md
- SECURITY.md
- ATTRIBUTION.md
- Architecture decision records

CAPABILITIES.md shall distinguish implemented, experimental, externally provided and planned functionality.

---

# 21. Success criteria

The success of SiliconCraft shall not primarily be measured through GitHub stars, commit counts or lines of code.

Primary measures of success shall include:

- Independently verified semiconductor designs.
- Successfully fabricated silicon.
- Accuracy against reference engineering tools.
- Reproducible design workflows.
- Supported manufacturing processes.
- Engineering usability.
- Active contributors.
- Reliability of published releases.
- Reduction in barriers to semiconductor development.

The ultimate objective is a comprehensive, free and open-source semiconductor engineering platform that can be confidently used to design, verify and manufacture integrated circuits.

---

**Project statement**

SiliconCraft exists to make the engineering of silicon accessible, transparent, reproducible and open to everyone.

From transistor to tapeout — without proprietary software barriers.
