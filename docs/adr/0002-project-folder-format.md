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
  Amended on 2026-12-23 by [ADR 0005](0005-abstract-views.md): a view file can have the member `abstract`.
  It is left out when a view has none, so the schema stays 1.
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
- **Brief denials on Windows:** a virus scanner, an indexer, a backup or a sync client that has a file
  open makes Windows deny renaming, replacing, removing or reading it, usually for milliseconds.
  Storage repeats an operation that fails with access denied (5), sharing violation (32) or lock
  violation (33). The waits start at 2 ms and double up to 250 ms, and all the waits of one call
  together last at most 2 seconds. Then the first error is reported, with its path. Windows gives no
  other code for a permission that is really missing, so that error also comes up to 2 seconds later.
  Every other error, and every error on other systems, is reported at once.
  - A denied rename, removal or hard link can have taken effect. Before each further try, storage
    looks at the files. The staged journal is recognised by its complete contents, a retired journal by
    its freshly reserved directory, a document or the technology lock by its bytes, and an export by the
    second link to its staged file. An operation that took effect counts as done and does not run again.
  - Waiting gives other programs time to write. After any wait, each document must again hold the bytes
    that the plan was checked against before it is replaced or removed. Otherwise recovery stops
    and keeps the journal, as above. A save that waited before it published its journal first checks the
    documents that it would change. If another program changed one, the save is refused without leaving a
    journal that recovery could never finish, so the project can still be opened.
  - A `project.toml` that appears while a project is being created is not replaced; the creation is
    refused. A wait while the documents are read makes storage read them again, until a reading needs no
    wait or finds the same bytes as the one before it, so that it never mixes the documents from before
    and after a wait.
  - A file or directory that must be new is never taken over, even if a denied try may have made it. A
    save then uses another staging directory and leaves the empty one. Creating a project reports that
    the folder is not empty.
  - Removing staging data after the outcome is decided is also repeated, and accepts "directory not
    empty" (145), because Windows can list a removed file until its last user closes it. It uses at most
    half of the waiting that is left, so that the steps after it can still wait. What still cannot be
    removed is left behind without failing the save.
  - Not repeated: taking the lock on `project.toml`, which already waits for the other session; reading
    the manifest or a file identity through an open handle; stepping through an opened directory
    listing; and flushing a directory, which happens only on Unix.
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
- A wait extends the time in which another program's change goes unnoticed, from milliseconds to at most
  2 seconds. This concerns documents that a save does not touch, the technology lock after a checked save
  has compared it, and the time between reading the documents and the technology lock in a load.
- The 2 seconds are for the whole call, so a very large save can still run out of them while every file
  is being scanned. If the journal is already published, the next save or load continues where it
  stopped. If not, the project is unchanged.
- Storage can recover from an interrupted process on Windows. Power-loss durability depends on
  directory syncing, which this implementation currently performs on Unix.
- Autosave recovery points and portable archives are still stubs.
