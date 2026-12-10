# Capabilities

What SiliconCraft can do today. A row moves to **Implemented** only when its tests pass in CI.
Planned work is in [DESIGN_SPEC.md](DESIGN_SPEC.md) §18. The stub crates in
[ARCHITECTURE.md](ARCHITECTURE.md) are design, not capabilities, and are not listed here until their
functions work.

| Capability | State | Where | Notes |
| --- | --- | --- | --- |
| Integer-nanometre length input (nm, um, mm, mil, in) | Implemented | `crates/units` | Ported from PCBCraft. No manufacturing-grid check yet. |
| Physical quantities with SI prefixes (Ω, F, H, V, A, W, Hz, s, m, K) | Implemented | `crates/units` | Ported from PCBCraft. SI prefixes, case-sensitive: `M` is mega. SPICE's case-insensitive suffixes (`M` = milli, `meg` = mega) need their own parser. |

States: **Implemented** (tested), **Experimental** (works, not yet trusted for real designs),
**External** (provided by another tool through an adapter), **Planned** (only in the design spec).
