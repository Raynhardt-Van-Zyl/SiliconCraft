# ADR 0001: Design database representation

- Status: accepted
- Date: 2026-12-10
- Spec: DESIGN_SPEC.md §6 (DB-001, DB-002, DB-005, DB-009, DB-010)
- Code: `crates/database`

## Decision

The `Database` holds flat tables keyed by typed identifiers: libraries, cells and views, each a
`BTreeMap<Id, Record>`. Objects refer to each other by id (`Cell::library`, `Library::cells`,
`CellView::cell`, `Instance::master`), never by pointer or index. A view owns its shapes,
instances, nets and ports, also as `BTreeMap`s keyed by id.

- **Identifiers** come from one `u64` counter per database, shared by every kind of object, starting
  at 1 and never reused. Removing an object retires its id. The counter is saved with the design, so
  ids survive save and load (DB-002). Amended on 2026-12-24 by [ADR 0008](0008-merging-branches.md): a merge of
  two branches can give new ids to objects of the branch that is merged in, so an id that was written down
  elsewhere keeps its meaning only along the other one.
- **Determinism:** every collection is ordered by id, and ids follow creation order, so iterating, and
  therefore serialising, the same edits gives the same result (DB-009).
- **Revisions:** every successful change advances the revision by one; a refused change does not
  (DB-010). Setting a value that an object already has is not a change: the revision stays, and a
  transaction that changes nothing leaves no undo step or audit entry. Transactions in
  `siliconcraft-commands` group changes; the revision a transaction ends at is the one its results
  name. At the counter limit the database remains readable, and operations that would advance the
  revision return `Refusal::Overflow`. A refused transaction, undo or redo leaves the design and its
  history intact.
- **Integrity:** the editing methods cannot create a dangling reference or a cyclic hierarchy (a
  placement that would is refused, across every kind of view). `Database::from_parts` checks data
  that arrives another way, such as from disk (DB-005). It also applies the edit-time name and
  geometry checks and rejects repeated cell IDs in a library and repeated parameter names in an
  instance.
- **Removal:** nothing refers to a shape, an instance or a port, so removing one is never refused for
  being in use. It takes its own references with it, and the net of a removed shape or port stays.
  Libraries, cells, views and nets are referred to, and have no removal yet.
- **Hierarchy:** an instance in a view of one kind places the master's view of the same kind. Array
  pitches are in the parent's coordinates, as in GDSII. Bounding boxes are computed per master and
  reused, not by flattening (DB-001); `flatten` exists but is explicit. It measures its result first and
  refuses more than 1 GiB, or more than 2^24 placed instances. No walk uses recursion, so depth has no
  limit of its own. Amended on 2026-12-22 by [ADR 0003](0003-schematic-representation.md): a schematic
  draws the symbols of its instances, so there `flatten` and bounding boxes use the master's symbol view.
  `hierarchy` still follows its schematic.
- **Derived data:** to keep edits fast, the tables hold an index of names beside each library and view,
  and beside each cell which cells it places, which cells place it, and a level that settles most cycle
  checks without a search. One module owns the tables and changes them together with the derived data.
  Loading works it out again. It is not in `DatabaseParts`, so it is never saved, and it takes no part
  in comparing or printing a design.
- **Copies:** copies of a database share their records, and an edit copies the ones it changes first.
  An edit that is refused, or that sets a value that is there already, copies nothing.
  Amended on 2026-12-23: the maps that the text above calls `BTreeMap` are now `SharedMap`s, in the tables, in
  the views and in the derived data. A `SharedMap` reads the same way, in the order of its keys, but copies of
  it share their nodes. It is a B+ tree with up to 32 entries in a node, and every node is behind an `Arc`. An
  edit copies the nodes from the root to one leaf that a copy still uses, five of them in a view of a
  million shapes, and changes nodes that no copy uses in place. Equality, printing and saving follow the
  entries, never the shape of the tree, so files on disk are the same bytes as before.
- **Undo:** each step of undo is a copy of the whole design before a transaction, so undo needs no inverse of
  any command. A step takes the memory of what the older state holds and the newer one does not. That is counted
  once, at the commit, by walking only the nodes that the two states do not share. Undo keeps the last
  200 steps, or fewer when they hold more than 1 GiB together, but always the last one. 1 GiB is about ten times
  a design of a million rectangles, and leaves room on a machine with 8 GB. `History::reach` says how many
  steps are left and how many were dropped, and for which reason. The count is an estimate from what the design
  asks of the allocator. For 200 steps it was within 6% of what an allocator counted. The limit does not include
  the steps to redo; the audit log; the copy that a session keeps of what it last saved; copies that a viewer or
  an open draft holds; and the design that a commit is building. The steps to redo hold what the design and the
  undo steps held before the undo. That can be about 1 GiB more than the design took, and the next transaction
  frees it.

## Alternatives considered

- **Nested ownership** (a library owns its cells, a cell its views): simpler to read, but every
  lookup by id has to search, and moving a cell between libraries means moving data.
- **Generational arenas** (`slotmap` and similar): fast, but slot reuse makes ids unstable across save
  and load unless a second, persistent id is kept, and it adds a dependency.
- **Per-kind counters:** shorter numbers, but an id would no longer identify an object on its own.
- **An undo log of inverse commands** (2026-12-23) instead of copies: small steps without a new map, but each command
  would need an inverse that restores ids, names and derived data exactly, and a mistake in one would show only
  when somebody undoes it.
- **A crate with persistent maps** (2026-12-23), such as `im`: it adds a dependency, and the count of what a
  step holds needs to see the nodes.
- **Other node sizes** (2026-12-23): for one moved rectangle of a million, nodes of 16 entries keep 3 KB, of 32
  5 KB, and of 64 8.6 KB. Looking up all of them in no order took 1.7 times as long with nodes of 16 as with 32, and
  no less with 64.

## Consequences

- Lookups are `O(log n)`. That is fine for M0; profiling at M1 scale may justify a faster map,
  as long as iteration order stays deterministic.
- Creating a cell, adding a view or a shape and placing an instance take logarithmic time, apart from
  the cycle check. That takes up to 256 steps, and now and then moves cells to a higher level. While
  nothing is removed, `n` distinct placements take at most in the order of `n * (256 + n / 256)` steps
  in any order, and a few steps each in the usual orders. Removing placements and making them again has
  no such bound: at worst each takes a walk over everything below its master, as before. The ignored
  tests in `crates/database/tests/scale.rs` and `crates/engine/tests/scale.rs` measure imports.
- A leaf of a view is the unit of sharing. Moving one rectangle in a view of a million takes about 0.1 ms and
  keeps less than 6 KB for undo, so 200 such steps take about 1 MB beside a design of 100 MB. Before the
  amendment of 2026-12-23 each step copied the whole view, 180 MB in about 0.15 s, and undo kept 6 of them.
- A step grows with the points of the shapes beside the changed one, because a copied leaf copies up to 32
  shapes with all their points. In a view of polygons with 2,000 points each, a step takes about 1 MB, and with
  8,191 points, the most in a GDSII record, 4 MB.
- The new maps read faster than the `BTreeMap`s did: over a million shapes, a full iteration and look-ups in
  no order took about half the time, and `flatten` less than before. A map that is built in order has full leaves
  and takes about half the memory. DRC, saves and imports take about as many processor cycles as before, or
  fewer. Adding keys in no order, such as the names of 100,000 ports, can take a third more time.
- The list of cells in a library is still one list, which is copied whole when the library gets a cell: about
  9 bytes for each cell, with some room for more.
- A placement that puts cells on another level, which few do, copies the record of each of those cells: 4.6 MB
  for 20,000 cells.
- `siliconcraft-commands` needs methods that restore an object under its old id, for undo. They are
  added with the commands, not before.
