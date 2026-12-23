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
  ids survive save and load (DB-002).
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
  reused, not by flattening (DB-001); `flatten` exists but is explicit. Amended on 2026-12-22 by
  [ADR 0003](0003-schematic-representation.md): a schematic draws the symbols of its instances, so
  there `flatten` and bounding boxes use the master's symbol view. `hierarchy` still follows its
  schematic.

## Alternatives considered

- **Nested ownership** (a library owns its cells, a cell its views): simpler to read, but every
  lookup by id has to search, and moving a cell between libraries means moving data.
- **Generational arenas** (`slotmap` and similar): fast, but slot reuse makes ids unstable across save
  and load unless a second, persistent id is kept, and it adds a dependency.
- **Per-kind counters:** shorter numbers, but an id would no longer identify an object on its own.

## Consequences

- Lookups are `O(log n)`. That is fine for M0; profiling at M1 scale may justify a faster map,
  as long as iteration order stays deterministic.
- `siliconcraft-commands` needs methods that restore an object under its old id, for undo. They are
  added with the commands, not before.
