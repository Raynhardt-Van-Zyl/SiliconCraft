# Capabilities

What SiliconCraft can do today. A row moves to **Implemented** only when its tests pass in CI.
Planned work is in [DESIGN_SPEC.md](DESIGN_SPEC.md) §18. The stub crates in
[ARCHITECTURE.md](ARCHITECTURE.md) are design, not capabilities, and are not listed here until their
functions work.

| Capability | State | Where | Notes |
| --- | --- | --- | --- |
| Integer-nanometre length input (nm, um, mm, mil, in) | Implemented | `crates/units` | Ported from PCBCraft. No manufacturing-grid check yet. |
| Exact integer geometry primitives | Implemented | `crates/geometry` | Grid check and snap, checked point arithmetic, rectangles, the eight Manhattan placement transforms (apply, compose, invert), polygon area, bounding box, angle class, simplicity, point containment, canonical form and segment intersection. Doubled polygon area is exact whenever the result fits `i128`. |
| Minimum distance between polygons, path length | Implemented | `crates/geometry` | Manhattan only; any-angle input is refused. |
| Manhattan path outlines | Implemented | `crates/geometry` | Exact integer polygons for supported open centrelines of positive even width, with square joins and flush, half-width or explicit nonnegative end extensions. Closed, reversing and self-contacting wires are refused. |
| Manhattan polygon decomposition | Implemented | `crates/geometry` | Simple axis-aligned polygons partition into deterministic rectangles with disjoint interiors. The decomposition uses integer comparisons across the full coordinate range. |
| Manhattan region Boolean operations | Implemented | `crates/geometry` | Exact union, intersection, difference, XOR, area and bounds. Results are canonical rectangles with disjoint interiors and retain uncovered holes. An edge or point alone yields an empty intersection. |
| Hierarchical layer regions and Boolean edits | Implemented | `crates/layout`, `crates/engine` | Layer queries include placed geometry and arrays. The engine can append result rectangles to an output layer in one undoable transaction. Region queries require supported Manhattan area geometry. |
| Exact spatial queries for a layout view | Implemented | `crates/spatial`, `crates/layout`, `crates/engine` | Incremental bounds index with closed-box range queries and exact nearest ordering over the full coordinate range. Session snapshots index authored shapes in one view at a recorded revision. |
| Hierarchical layout viewport queries | Implemented | `crates/layout`, `crates/engine` | Session snapshots index each reachable definition once and return placed shape IDs, layers, instance paths and clipped bounds. The range visitor can stop early, and exact pruning skips disjoint array blocks. Queries use closed bounds. |
| Hierarchical GDSII layout export | Implemented | `crates/formats`, `apps/cli` | Writes one top layout and its reachable masters on the 1 nm grid. Supports Manhattan boundaries, reflected quarter-turn references and orthogonal arrays with integer pitches. Explicit layer mappings are required. Native instance names have no GDSII field. |
| Hierarchical GDSII layout import | Implemented | `crates/formats`, `crates/engine`, `apps/cli` | Imports named Release 6 structures as editable cells on the nominal 1 nm grid. Supports forward references and the same boundary and placement subset as export. `import-gds` accepts an explicit destination and layer mappings and saves the imported hierarchy together. A session can undo the import in one step. |
| Design database: libraries, cells, views, shapes, instances, nets | Implemented | `crates/database` | Stable ids, revisions, read-only libraries, cycle-free hierarchy, hierarchy listing, flattening and hierarchical bounding boxes, including supported Manhattan paths. Loading applies edit-time name and shape checks and rejects repeated library members and instance parameters. [ADR 0001](docs/adr/0001-design-database-representation.md). |
| Transactions, undo, redo and audit log | Implemented | `crates/commands` | All-or-nothing transactions written against a revision. Previews change nothing. Undo and redo never rewind revisions or reuse ids. Snapshot-based, last 200 transactions. A layout append resolves references between cells within its batch. |
| Project folders, journaled saves and technology locks | Implemented | `crates/storage` | One JSON file per library and view. Identical designs produce identical bytes. Loading validates design files and finishes interrupted saves. [ADR 0002](docs/adr/0002-project-folder-format.md). |
| Installed PDK package metadata, layers, rules and vias | Implemented | `crates/pdk` | Loads versioned packages with exact manufacturing grids and GDS mappings. Validates optional native rules and vias against declared layers. Verifies package content against a SHA-256 lock and discovers installed versions. [Package format](docs/pdk-package-format.md). |
| Headless session: create, edit, undo, redo, save and reopen | Implemented | `crates/engine` | The shared session supports previews, a session-local audit log and change events. Saves check the manifest, technology lock and last loaded or saved design for conflicts. |
| CLI project creation, library creation and inspection | Implemented | `apps/cli` | `new`, `add-library` and `info` support human-readable and JSON output. `new --pdk` binds an installed package. `info --pdk` verifies the supplied package against the recorded lock. |
| Physical quantities with SI prefixes (Ω, F, H, V, A, W, Hz, s, m, K) | Implemented | `crates/units` | Ported from PCBCraft. SI prefixes, case-sensitive: `M` is mega. SPICE's case-insensitive suffixes (`M` = milli, `meg` = mega) need their own parser. |

States: **Implemented** (tested), **Experimental** (works, not yet trusted for real designs),
**External** (provided by another tool through an adapter), **Planned** (only in the design spec).
