# Capabilities

What SiliconCraft can do today. A row moves to **Implemented** only when its tests pass in CI.
Planned work is in [DESIGN_SPEC.md](DESIGN_SPEC.md) §18. The stub crates in
[ARCHITECTURE.md](ARCHITECTURE.md) are design, not capabilities, and are not listed here until their
functions work.

| Capability | State | Where | Notes |
| --- | --- | --- | --- |
| Integer-nanometre length input (nm, um, mm, mil, in) | Implemented | `crates/units` | Ported from PCBCraft. No manufacturing-grid check yet. |
| Exact integer geometry primitives | Implemented | `crates/geometry` | Grid check and snap, checked point arithmetic, rectangles, the eight Manhattan placement transforms (apply, compose, invert), polygon area, bounding box, angle class, simplicity, point containment, canonical form, segment intersection. Overflow is refused, never wrapped. |
| Minimum distance between polygons, path length | Implemented | `crates/geometry` | Manhattan only; any-angle input is refused. |
| Design database: libraries, cells, views, shapes, instances, nets | Implemented | `crates/database` | In memory only until `storage` lands. Stable ids, revisions, read-only libraries, cycle-free hierarchy, hierarchy listing, flattening and hierarchical bounding boxes (paths refused until `Path::to_polygon` exists). [ADR 0001](docs/adr/0001-design-database-representation.md). |
| Transactions, undo, redo and audit log | Implemented | `crates/commands` | All-or-nothing transactions written against a revision; stale ones are refused as conflicts. Previews change nothing. Undo and redo never rewind revisions or reuse ids. Snapshot-based, last 200 transactions. A command cannot yet refer to an object created earlier in the same transaction. |
| Project folders: create, save, load, technology lock | Implemented | `crates/storage` | One JSON file per library and per view, byte-identical for identical designs; crash-safe journaled saves; strict loading that names the bad file. No folder lock, autosave recovery or archives yet. [ADR 0002](docs/adr/0002-project-folder-format.md). |
| Physical quantities with SI prefixes (Ω, F, H, V, A, W, Hz, s, m, K) | Implemented | `crates/units` | Ported from PCBCraft. SI prefixes, case-sensitive: `M` is mega. SPICE's case-insensitive suffixes (`M` = milli, `meg` = mega) need their own parser. |

States: **Implemented** (tested), **Experimental** (works, not yet trusted for real designs),
**External** (provided by another tool through an adapter), **Planned** (only in the design spec).
