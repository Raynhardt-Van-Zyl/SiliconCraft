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

Amended on 2026-12-24 by [ADR 0008](0008-merging-branches.md): a folder `before-merge-<number>` has the project
as it was before a merge. It is a project of its own, and nothing else reads it.

- **File names use ids, not names.** Ids never change and are safe on every filesystem (no
  reserved Windows names, no case clashes, no characters to escape). Names are inside the files.
- **Deterministic bytes (DB-009):** pretty-printed JSON, two-space indent, `\n` line endings and a
  final newline; struct fields in declaration order; every list in id order. The same design
  always saves to the same bytes, and a save that changes nothing writes nothing.
- **Schema versions (DB-008):** `project.toml` names the schema. A newer schema is refused; an
  older one is refused until a migration exists. `design.json` carries a format tag as well.
  Amended on 2026-12-23 by [ADR 0005](0005-abstract-views.md): a view file can have the member `abstract`.
  It is left out when a view has none, so the schema stays 1.
  Amended on 2026-12-25 by [ADR 0010](0010-layout-of-an-instance.md): an instance can have the member `placed_for`,
  under the same rule. An older version refuses a file that has it.
- **Strict reading:** unknown fields, a file whose id or folder does not match its contents, an id
  listed twice and anything `Database::from_parts` rejects (dangling references, duplicate names,
  cyclic hierarchy) make the load fail with the file named. Nothing is repaired silently.
  Amended on 2026-12-25 by [ADR 0010](0010-layout-of-an-instance.md), with one exception: a `placed_for` that names no
  instance does not stop the load, and one with a number that the counter has not reached is cleared.
- **Crash safety:** after a crash or a power loss at any moment, a project opens with the whole old or
  the whole new design. A save works in these steps, and `journal.rs` states them in more detail:
  1. *Prepare:* write the new contents of every changed file beside it, as `V3.json.siliconcraft-tmp`,
     and the journal in a staging folder. The journal has the length and SHA-256 of every changed file,
     before and after.
  2. *Check* that each of these files still holds what the save has read and can be replaced.
  3. *Commit* by renaming the staging folder to `.siliconcraft-save`.
  4. *Publish:* rename the new contents over the old files, and remove the files that are gone.
  5. *Retire* the journal: rename it to `.siliconcraft-save-retired-*` and delete it.

  The next save or load finishes a save that was cut off after its commit. If another program changed one
  of the files meanwhile, that stops and keeps the journal. A file to remove that is already gone counts
  as removed. If the new contents of a file are missing or damaged, the save is undone while no file has
  changed yet, and otherwise stops too. The idea of a journal published by a rename comes from PCBCraft's
  `pcbcraft-storage` (ATTRIBUTION.md).
- **Flushes:** each file is flushed once. The guarantee needs every flush below. The tests lose power
  between any two file operations and fail without any one of them.

  | Flushed | Without it a power loss can leave |
  | --- | --- |
  | The new contents and the journal, before the commit | A journal whose new contents are empty |
  | The folders that hold them, before the commit (Unix) | Some new files, and a journal whose other new contents are missing |
  | The project folder, after the commit and before a recovery publishes (Unix) | Some new files, and no journal to finish the others |
  | The folders of the documents, after publishing (Unix) | Some old files, and no journal any more |
  | The project folder, after the journal is renamed (Unix) | The journal back in place with its files deleted |

  Windows has no call that flushes a folder. The save relies on NTFS to log changes to names in order, so
  that the states of the rows for Unix do not arise there. Microsoft does not promise this, and the tests
  use a model of a disk rather than a machine that loses power. A power loss can undo a save that was just
  reported as done. Other filesystems on Windows, such as exFAT, keep no order.
- **Failures before the commit leave the old design:** a full or read-only disk, a missing right, a
  read-only file, and a file that another program keeps open are refused with the path. Everything that
  takes space on the disk happens before the commit.
- **Failures after the commit leave the new design:** for example, another program opens a file after the
  check and keeps it open for longer than the save waits. The error says that the design is saved. The next
  save or load, of any program, finishes the save.
- **Saving again after a failed save:** a session can edit on and save again, whichever step failed and however
  often. Then the folder holds exactly the session's design and nothing of the failed save. A checked save goes
  on only from a design that its session has read from the folder or left there. After a failure this can be one
  of two designs, which the session keeps:

  | The save failed | The session goes on from |
  | --- | --- |
  | Before the commit | The earlier design |
  | At the commit, and the system may have done it although it reported an error | Whichever of the two the folder then gives |
  | After the commit, before any new file was in place | The new design, or the earlier one: the save is undone if its new contents are lost before it is finished |
  | After the commit, with a new file in place | The new design |

  The next save first finishes an interrupted one, its own or another program's, then finds out which design is
  there, and only then writes. The order in which programs do this makes no difference: whoever comes first
  leaves the same design. If another program saved something else meanwhile, the folder holds neither design,
  and the save is refused as a conflict. A program that still has the design from before the failed save open is
  refused too, because the failed save came first.
- **What a failed save says:** a file error says that nothing was saved, that the design is saved all the same, or
  that this is not known, as in the second row above. The last saved revision of the session and what the
  MCP server says about unsaved changes agree with it. If it is not known, they count the design as unsaved until
  the next save. A disk or a network folder that is gone when the commit fails is such a case: the journal that is
  not found there may exist. Another case is saving the same design again after a save that was committed with none
  of its files in place. If the new save fails before it has read the folder, and the first one no longer waits
  there, that one may have been finished or undone. A design that was opened here, or whose save cannot be undone,
  still counts as saved when saving it again fails, and the message says that the project had it already.
- **Journal versions:** this is version 2. Version 1 kept the old and the new contents of every changed
  file in the journal, and so wrote and flushed up to three files for each. A save of version 1 that was
  cut off is finished by this version. A program that knows only version 1 refuses to open or save a
  project with a journal of version 2 and names that version. It can open the project again once this
  version has.
- **Leftovers:** a crash, or a file that another program keeps open, can leave `*.siliconcraft-tmp` files and an
  unused `.siliconcraft-stage-*` or `.siliconcraft-save-retired-*` folder. None of them affects the design. The
  next save that changes something removes them, and so does the first save of a session after one that failed
  after its commit.
- **Brief denials on Windows:** a virus scanner, an indexer, a backup or a sync client that has a file
  open makes Windows deny renaming, replacing, removing or reading it, usually for milliseconds.
  Storage repeats an operation that fails with access denied (5), sharing violation (32) or lock
  violation (33). The waits start at 2 ms and double up to 250 ms, and all the waits of one call
  together last at most 2 seconds. Then the first error is reported, with its path. Windows gives no
  other code for a permission that is really missing, so that error also comes up to 2 seconds later.
  Every other error, and every error on other systems, is reported at once.
  - A denied rename, removal or hard link can have taken effect. Before each further try, storage
    looks at the files. The staged journal and a document are recognised by their length and SHA-256, a
    retired journal by a name that nothing had before, the technology lock by its bytes, and an export by the
    second link to its staged file. An operation that took effect counts as done and does not run again.
  - A step that covers many files tries each of them once, on eight threads. Then it waits once for all
    that were denied and tries those again. So the limit does not depend on the number of files.
  - Waiting gives other programs time to write. After any wait, each document must again hold the bytes
    that the plan was checked against before it is replaced or removed. Otherwise recovery stops
    and keeps the journal, as above. A save that waits before its commit checks all the documents that it
    would change again. If another program changed one, the save is refused without leaving a
    journal that recovery could never finish, so the project can still be opened.
  - A `project.toml` that appears while a project is being created is not replaced; the creation is
    refused. A wait while the documents are read makes storage read them again, until a reading needs no
    wait or finds the same bytes as the one before it, so that it never mixes the documents from before
    and after a wait.
  - A file or directory that must be new is never taken over, even if a denied try may have made it. A
    save then uses another staging directory and leaves the empty one. Creating a project reports that
    the folder is not empty.
  - Removing staging data after the outcome is decided is also repeated, and accepts "directory not
    empty" (145), because Windows can list a removed file until its last user closes it. This and the
    look for what earlier saves left behind use at most half of the waiting that is left, so that the
    steps after them can still wait. What still cannot be removed is left behind without failing the save.
  - Not repeated: taking the lock on `project.toml`, which already waits for the other session; reading
    the manifest or a file identity through an open handle; stepping through an opened directory
    listing; and flushing a directory, which happens only on Unix.
- **Concurrent sessions:** storage uses an advisory lock on `project.toml` to serialise project
  loads, journal recovery and saves. The engine reads the manifest, design and technology lock
  together. A session checks the opened manifest's file identity and contents and compares the design that
  it last read or saved with the current files under the same lock as publication. With a matching manifest, a
  save also succeeds when the requested design is already on disk.
- **A technology lock can be added later.** Amended on 2026-12-24: a project that was made without a PDK package can
  get one, once. The engine compares the design with the package and refuses one that the design can't be used with.
  Then storage adds `technology.lock` and changes no other file. The format stays the same and so does the schema, so
  version 0.1.0 opens the project. It also loads the package, unless that has a field that 0.1.0 does not know, such as
  `finger_count` or `abutted_min_nm` in the package for IHP SG13G2. Then it opens the project only without the package.
  - It is added under the lock on `project.toml`, after an interrupted save is finished, and only if the folder holds
    the design that was compared. The contents are flushed in `technology.lock.siliconcraft-tmp`, which is then
    renamed, and on Unix the folder is flushed. After a crash or a power loss at any moment the project has the whole
    lock or none.
  - A session that opened the project before can't save any more, because a checked save compares the lock. It has to
    add the same package itself or open the project again.
  - A file error says that nothing was added, that the project has the package all the same, or that this is not
    known. Adding the same package again is no error, so doing that settles it.
  - No command replaces or removes a lock. Another version of a package can change what a layer or a device is, and
    a design would first have to be compared with that as well.
- **Other files are left alone.** Only `design.json` and the numbered files in the four design
  folders belong to SiliconCraft; a README, notes or scripts in the folder survive every save.
  Amended on 2026-12-24 by [ADR 0008](0008-merging-branches.md): a new project also has a `.gitattributes`, which
  keeps Git from joining two versions of a design file. Saves leave it alone, and a project works without it.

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
- Another program's change goes unnoticed if it comes after storage has looked for the last time: at a
  document that the save does not touch when the save begins, at one that it writes just before the commit.
  The time from there to the end of the save is milliseconds for a change to a few files, and up to the time
  in the table below for many. A wait adds at most 2 seconds. The same holds for the technology lock after a
  checked save has compared it, and for the time between reading the documents and the technology lock in a
  load.
- The 2 seconds are for the whole call. While another program keeps a file of an interrupted save open, every
  save and load fails after them, and says that the interrupted save has to be finished first. Edits then stay
  in the memory of their session.
- If another program changes a document while a committed save waits, no save and no load finishes that save,
  because this would overwrite the change. They are refused as a conflict that names the document, until it
  holds what it held before the save or what the save was to write. The new contents may still be beside it, in
  its `*.siliconcraft-tmp` file. The session can save again after that. Until then it counts its design as unsaved,
  also if an earlier message said that the design is saved, because the project does not open.
- If something removes such a `*.siliconcraft-tmp` file before the save has put it in place, the save is refused as a
  conflict that names it, and its design counts as unsaved. The next save or load undoes the save if none of the new
  files is in place. Otherwise the project opens only once this file holds what the save wrote to it.
- One change by another program is not noticed: putting back exactly the design from before a failed save,
  when this looks the same as a save that was undone. That is so if none of the new files was in place when
  the save failed or if another program's change had stopped it, and if the session has not seen the new design
  in the folder since. The session then saves over the design that it started from, so nobody's work is lost.
- Times on a Windows 11 laptop with a virus scanner and other work running, for cells with one layout of
  four rectangles each (`crates/storage/tests/scale.rs`):

  | Cells | First save | Save after a change to one cell | Open |
  | --- | --- | --- | --- |
  | 1,000 | 2 s | 0.1 s | 0.05 s |
  | 10,000 | 15 to 26 s | 0.3 to 1.4 s | 0.3 to 0.5 s |
  | 100,000 | 4.5 min | 4 min | 7 min |

  A first save takes about 2 ms for each file. About three quarters of that is for creating and flushing it, and
  the rest for the rename. New files are not read back, so the check before the commit takes hardly any time.
- A checked save and a load read every document, because a change that keeps the size and the time of a file
  would otherwise go unnoticed. That is quick while the scanner remembers the files. On this laptop, with
  less than 3 GB of memory free, it remembered 20,000 files but not 50,000. It then examines all of them
  again each time, which takes 2 to 5 ms for each file in any program. The minutes for 100,000 cells after
  the first save come from this.
- A save keeps no copy of the design in memory. It holds the fingerprints and paths of the documents, about
  1 KB for each, and a small buffer for each thread. Only when the files on disk hold other bytes than the
  opened design would give does it load that design a second time to compare the two.
- Autosave recovery points and portable archives are still stubs.
