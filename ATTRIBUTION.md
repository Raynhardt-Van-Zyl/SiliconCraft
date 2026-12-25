# Attribution

SiliconCraft's own code is MIT OR Apache-2.0. This file lists what came from elsewhere. Add to it in
the same PR whenever you bring something in: source, revision, licence, and what changed. Each ported
source file also names its origin in a header comment.

SiliconCraft is an independent project. It is built on the work of the
[Tangency Labs](https://github.com/tangency-labs) Craft projects and follows their architecture,
but it is not made, endorsed or maintained by Tangency Labs.

## Upstream projects

| Project | Repository | Licence | Revision read | How SiliconCraft uses it |
| --- | --- | --- | --- | --- |
| PCBCraft | <https://github.com/tangency-labs/pcbcraft> | MIT OR Apache-2.0 | `94de587cd2fd09d391d1f5565225e5022cc6e6a4` | Workspace conventions, contributor rules, ported crates (below) |
| SolidCraft | <https://github.com/tangency-labs/solidcraft> | MIT OR Apache-2.0; brand and icon artwork under the SolidCraft Brand Licence | `646061fe14418fe9e37a9209d5234ee273a4c2c5`; the ported MCP server at `6fc7c8262cbb9e9fc5b3a422383a502256fde73f` | Ported MCP protocol code (below) and planned git dependencies on its shared crates (DESIGN_SPEC.md §5.4) |
| solidcore | <https://github.com/tangency-labs/solidcore> (mirror of `solidcraft/solidcore`) | Apache-2.0 (a port of NVIDIA's USD BRep SMLib) | `d0689e4255dcfad646b134097df645ef37eab376` | Not used yet; candidate for 3D die and package views (DESIGN_SPEC.md §5.4) |

Copyright: PCBCraft is copyright 2026 PCBCraft contributors. SolidCraft is copyright 2026 SolidCraft
contributors. solidcore is copyright 2026 The solidcore contributors; USD BRep is copyright
2020-2026 NVIDIA CORPORATION & AFFILIATES. When SiliconCraft distributes solidcore or SolidCraft
code, it carries their `NOTICE` files as Apache-2.0 section 4(d) requires.

What SiliconCraft does **not** use: the SolidCraft and PCBCraft names, logos, app icons and brand
kits, and SolidCraft's interface icon artwork (`solidcraft-look`). These are not under
MIT OR Apache-2.0, and using them in another program needs the SolidCraft maintainers' written
permission (SolidCraft `LICENSE-BRAND`).

## Ported code

### Units and quantities (`crates/units`)

`crates/units` (`siliconcraft-units`) is ported from PCBCraft's `pcbcraft-units` (`crates/units`)
at revision `94de587cd2fd09d391d1f5565225e5022cc6e6a4`, MIT OR Apache-2.0, copyright 2026 PCBCraft
contributors.

- `src/quantity.rs`, `src/quantity/model.rs` and `src/quantity/tests.rs` are unchanged apart from
  a header comment naming their source.
- `src/lib.rs` keeps PCBCraft's whole-nanometre `i64` length contract, `parse_length`,
  `edit_label`, `LengthError` and `MAX_LENGTH_NM`. SiliconCraft adds the `Nm` and `Um` units and
  the `micron` and `µm` spellings, makes the micrometre the default, replaces the two-unit
  `toggled` with `Unit::ALL`, and rewrites the tests for IC-scale values.

### MCP protocol (`apps/mcp/src/protocol`)

The files in `apps/mcp/src/protocol` are ported from SolidCraft's `solidcraft-mcp-server`
(`crates/mcp-server`) at revision `6fc7c8262cbb9e9fc5b3a422383a502256fde73f`, MIT OR Apache-2.0,
copyright 2026 SolidCraft contributors. `apps/mcp/src/protocol/NOTICE` carries the part of its NOTICE
that covers this code and its MIT licence text.

- `server.rs` comes from `src/server.rs` and `src/content.rs`. It keeps the JSON-RPC framing, bounded
  lines, batches, version negotiation and the tool methods. HTTP, resources, prompts, completions,
  images, progress and cancellation are left out. SiliconCraft requires one `initialize` with a client
  name, returns arguments that break a schema as a tool error, explains tools that are switched off,
  and limits batches to 16 messages.
- `schema.rs` comes from `src/schema.rs`. The argument check covers ranges, lengths, patterns and
  nested values, and null or a quoted boolean no longer passes. SolidCraft's own hints are left out.
- `tests.rs` adapts the cases of `src/tests.rs` for the methods that remain, and adds more.

## Designs followed, without code

- `crates/commands` follows the session and undo design of PCBCraft's `pcbcraft-engine` (`Session` in
  `crates/engine/src/authoring.rs`, revision `94de587cd2fd09d391d1f5565225e5022cc6e6a4`):
  whole-state snapshots for undo and redo, an expected revision on every change, previews that
  change nothing, and identifier counters and revisions that undo never rewinds. The code is
  SiliconCraft's own.
- `crates/storage/src/journal.rs` follows the crash-safe save of PCBCraft's `pcbcraft-storage`
  (`crates/storage/src/folder.rs`, same revision): stage a journal of the changed documents, publish it
  by renaming the staging folder, replay it, and stop recovery when a file changed outside the save.
  SiliconCraft keeps the new contents beside the documents instead of in the journal, recognises
  contents by length and SHA-256, and uses the project manifest for its advisory lock. The code is
  SiliconCraft's own.

## Process design kits

No file, layer number, design rule limit or rule text of a PDK is in this repository. `siliconcraft-cli build-pdk` reads them from
the user's own copy, and the package that it writes carries the licence of that PDK.

| PDK | Repository | Licence | Revision read | How SiliconCraft uses it |
| --- | --- | --- | --- | --- |
| IHP Open PDK, SG13G2 | <https://github.com/IHP-GmbH/IHP-Open-PDK> | Apache-2.0 | `e73adb4045731ddec21634146d536380057f6a26` | `crates/pdk/src/build/ihp_sg13g2.rs` names its layers, rules, settings and transistors, and says in our own words which kind of rule each is. Hashes of the rule texts show whether a text has changed |

The mapping was written from the rule tables and the layout rules document of the PDK. No script of its rule decks was read, only
the JSON file with their limits. IHP does not make or endorse SiliconCraft.

## Crates from crates.io

These are the direct dependencies, used unchanged. `Cargo.lock` has the exact version and checksum of each, and
of the crates that they bring.

| Crate | Licence | Used for |
| --- | --- | --- |
| [`serde`](https://crates.io/crates/serde), [`serde_json`](https://crates.io/crates/serde_json) | MIT OR Apache-2.0 | Project files, JSON reports and MCP messages |
| [`toml`](https://crates.io/crates/toml) | MIT OR Apache-2.0 | The project manifest and PDK packages |
| [`sha2`](https://crates.io/crates/sha2) | MIT OR Apache-2.0 | SHA-256 of PDK packages, saved files and the files of simulator runs |
| [`winapi-util`](https://crates.io/crates/winapi-util) | Unlicense OR MIT | The file identity of an open project manifest, on Windows only |
| [`miniz_oxide`](https://crates.io/crates/miniz_oxide) | MIT OR Zlib OR Apache-2.0 | The compressed blocks of OASIS files |
| [`eframe`](https://crates.io/crates/eframe), with `egui` | MIT OR Apache-2.0 | The desktop window. The fonts that egui can bring are switched off, so none is distributed: the app reads one of the system. |
| [`egui_kittest`](https://crates.io/crates/egui_kittest) | MIT OR Apache-2.0 | Tests of the desktop window |
| [`proptest`](https://crates.io/crates/proptest) | MIT OR Apache-2.0 | Tests with generated inputs, in most crates |

## GDSII stream format

The GDSII reader and writer follow the public translation of the Calma GDSII Stream Format Release 6 manual
at revision `9b181ad`. Exports of axis-parallel boundaries were checked with GDSTK 1.0.0 (BSL-1.0), and a
reader test has placement records from it. Wires, labels and sloped boundaries have not been compared with
another tool.
[Stream format reference](https://github.com/nescirem/GDSII_Stream_Format/blob/9b181ad6b57037acca16f6f69e23407fa06d74e4/README.md)
· [GDSTK release](https://github.com/heitzmann/gdstk/releases/tag/v1.0.0)

## OASIS format

The OASIS reader and writer follow the public draft of the standard, SEMI Draft Document 3626 of 2003-04-23. No file
has been exchanged with another tool.
[Draft of the standard](https://web.archive.org/web/2016/http://www.wrcad.com/oasis/oasis-3626-042303-draft.pdf)

## Workspace conventions

Adapted from PCBCraft at revision `94de587cd2fd09d391d1f5565225e5022cc6e6a4`, MIT OR Apache-2.0:

- `rustfmt.toml` and `clippy.toml`: copied unchanged.
- `Cargo.toml`: the workspace layout (`resolver = "3"`, edition 2024, Rust 1.95), the workspace
  lints and the `ci` profile follow PCBCraft's. PCBCraft's dependencies, release profile and egui
  patches are not included.
- `deny.toml`: PCBCraft's licence allow-list and source rules, without its exceptions for the
  SolidCraft brand-licensed crates, and allowing git dependencies from `tangency-labs/pcbcraft`.
- `AGENTS.md`, "Licence and sources": adapted from PCBCraft's `AGENTS.md`, "License and sources:
  the rule that can't be undone", with IC design tools in place of KiCad.
- `LICENSE-APACHE`: the Apache License 2.0 text, as in PCBCraft. `LICENSE-MIT` follows PCBCraft's
  with SiliconCraft's copyright line.
- This file's format follows PCBCraft's `ATTRIBUTION.md`.
- `.github/ISSUE_TEMPLATE/bug_report.yml`: adapted from PCBCraft's bug report form.
