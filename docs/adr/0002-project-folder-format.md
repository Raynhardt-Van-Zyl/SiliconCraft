# ADR 0002: Project folder format

- Status: accepted
- Date: 2026-12-10
- Spec: DESIGN_SPEC.md §12.3 (native project format), DB-002, DB-008, DB-009
- Code: `crates/storage`

## Decision

A project is a folder of small text files, one per library and one per view, so that a change to
one cell touches only that cell's files and Git diffs and merges stay readable.

```text
amplifier/
├── project.toml           name, schema_version, created_with (TOML, as the spec names it)
├── technology.lock        PDK name, version and SHA-256, once a PDK is chosen (TOML)
├── design.json            format tag "siliconcraft-design/1", id counter, revision
├── libraries/L<id>.json   a library and its cells
├── layouts/V<id>.json     layout views
├── schematics/V<id>.json  schematic views
└── views/V<id>.json       symbol, abstract, behavioural and extracted-netlist views
```

- **File names use ids, not names.** Ids never change and are safe on every filesystem (no
  reserved Windows names, no case clashes, no characters to escape). Names are inside the files.
- **Deterministic bytes (DB-009):** pretty-printed JSON, two-space indent, `\n` line endings and a
  final newline; struct fields in declaration order; every list in id order. The same design
  always saves to the same bytes, and a save that changes nothing writes nothing.
- **Schema versions (DB-008):** `project.toml` names the schema. A newer schema is refused; an
  older one is refused until a migration exists. `design.json` carries a format tag as well.
- **Strict reading:** unknown fields, a file whose id or folder does not match its contents, an id
  listed twice and anything `Database::from_parts` rejects (dangling references, duplicate names,
  cyclic hierarchy) make the load fail with the file named. Nothing is repaired silently.
- **Crash safety:** a save stages every changed file and its previous bytes, publishes a journal
  by renaming the staging folder into `.siliconcraft-save`, then writes the files. The next save
  or load finishes an interrupted save. After the new files are durable, recovery moves the journal
  into a fresh `.siliconcraft-save-retired-*` directory. It syncs the renamed directory entries before
  removing the journal on platforms that support directory syncing. A terminated process can leave
  an abandoned staging or retirement directory. If another program changed one of the files
  meanwhile, recovery stops and keeps the journal. This follows PCBCraft's
  `pcbcraft-storage` design (ATTRIBUTION.md).
- **Concurrent sessions:** storage uses an advisory lock on `project.toml` to serialise project
  loads, journal recovery and saves. The engine reads the manifest, design and technology lock
  together. A session checks the opened manifest's file identity and contents and compares its saved
  design to the current files under the same lock as publication. With a matching manifest, a retry
  after an interrupted save succeeds when the requested design is already on disk.
- **Other files are left alone.** Only `design.json` and the numbered files in the four design
  folders belong to SiliconCraft; a README, notes or scripts in the folder survive every save.

## Alternatives considered

- **One file for the whole project:** simplest, but every edit rewrites it and parallel work on
  different cells conflicts in Git.
- **Files named after cells:** friendlier to browse, but renames move files, and cell names would
  need escaping and Windows device-name checks.
- **A binary or database format (SQLite):** fast, but not diffable or mergeable, against §12.3.

## Consequences and open points

- Pretty-printed coordinates take four lines per point; a compact one-line form for points may
  come later as a new format version.
- The advisory lock coordinates SiliconCraft operations. External tools should avoid replacing
  `project.toml` or modifying design files while an operation is underway.
- Storage can recover from an interrupted process on Windows. Power-loss durability depends on
  directory syncing, which this implementation currently performs on Unix.
- Autosave recovery points and portable archives are still stubs.
