# ADR 0010: Placing the layout of a schematic instance

- Status: accepted
- Date: 2026-12-25
- Spec: DESIGN_SPEC.md §4.1, §4.2, §6.2 (DB-007), §9
- Code: `crates/database/src/placed_for.rs` and `merge/links.rs` for the record, `crates/engine/src/placing.rs` for
  the command, `crates/engine/src/cross_probe/meant.rs` for the check, `crates/pcell/src/name.rs`, and
  `apps/cli/src/place.rs`

## The problem

`crates/pcell` draws transistors, and no command called it. So a person drew every transistor of a layout by hand,
although the schematic already says which ones are needed. And where a comparison cannot tell two transistors apart,
or finds nothing because the wires are missing, nobody could say which cell was drawn for which instance
([ADR 0007](0007-cross-probing.md)).

## Decision

`siliconcraft-cli place-layout` places the layout of instances of a schematic in the layout of the same cell. It
records in each placed cell which instance it is for, in the same transaction. The record says what was meant. It is
no evidence, so everything that uses it compares it with the drawing first, and one that the drawing contradicts is
reported and not followed.

### The record

`Instance::placed_for` in a layout holds the identifier of an instance. It is the last member of an instance in the
file and is left out where there is none, so projects without it keep their files byte for byte, and all keep schema
version 1. A version from before this record refuses a project that has one, and names the member. It does not drop
it.

`Database::layout_link` is the only reader. It gives one of three states:

| State | When |
| --- | --- |
| `None` | Nothing is recorded, as for everything that was drawn by hand or imported |
| `To(instance)` | The schematic of the same cell has the instance, both have the same name byte for byte, and the placed cell is no array |
| `Gone(instance)` | A record is there and leads nowhere |

The name is compared because of files. An identifier is never used twice in one design, but two branches give out the
same ones, and files that somebody merged by hand can have the layout of one and the schematic of the other. Then the
number of the record belongs to another instance, which has another name as a rule. No command renames an instance.
One that does so later has to rename the placed cell in the same transaction.

Only `cell.place_for` (`Command::PlaceFor`) writes a record. The placed cell gets the name of the instance, so there
can be one for each. Placing a cell or an array in any other way, importing and appending layouts record nothing.
Moving, turning and editing the shapes of a placed cell keep the record. Removing the instance from the schematic is
allowed, and the record then leads nowhere. An instance that is drawn again with the same name has a new identifier,
so the old record does not lead to it.

A record never stops a project from opening. One with a number that the counter of the design has not reached is
cleared while loading, because the next new instance would get that number. The next save that changes something
writes the file without it. Raising the counter would also be safe, but one damaged record could then use up all
numbers.

GDSII, OASIS and LEF files do not carry records, and exports are the same with and without them.

### What is placed

- **A transistor of the PDK** becomes one generated cell with all of its fingers and copies.
- **A cell of the design** is placed as it is, if its layout has something in it.
- **Everything else is refused,** with the reason: resistors, capacitors and other devices, a transistor that the
  package has no `[devices.layout]` for, and a cell without a layout.

What a transistor looks like comes from the values of the instance and nothing else, and nothing is rounded:

- `w` and `l` have to be set. They are read in metres, as an exact decimal, and have to be whole nanometres. So `1u`,
  `1000n` and `1e-6` are 1000 nm, and `300.5n` is refused. The generator refuses what is off the grid or outside the
  limits of the device.
- If the package names a parameter that counts fingers, `w` is the width of all of them, as in a comparison.
  `w=2u l=100n ng=2 m=3` is three copies of two fingers of 1000 by 100 nm. `w=1u ng=3` is refused. Without such a
  parameter `w` is one finger.
- `m` is the number of copies. All are in one cell, side by side and not connected.
- Any other value that is set, such as `ad`, is refused unless the caller names it as one to ignore, because the
  drawing would not show it. The report lists what was ignored. `w`, `l`, `m` and the finger count cannot be ignored.
- A transistor gets a contact to its well or to the substrate. Without one, a layout does not say which net the bulk
  is on. Leaving it out needs `--no-tap`. The command never does so by itself.

All asked instances are placed or none, and the refusal lists what is wrong with each.

### Generated cells

They are in the library with the name of the package, where the symbols of its devices are too. Equal transistors
share one cell. Its name is the start of the device name and 16 hexadecimal digits of a SHA-256 over the generator and
its version, the package, the parameters and every shape, such as `nmos_core_2359b8bb00547b49`. So another version of
a generator or a package never changes what is placed already. With room for a number behind it, the name fits in
GDSII Release 6.

Somebody can edit such a cell afterwards. So a cell with the right name is only used if its shapes are exactly those
that the generator makes now. An edited one is never used, changed or replaced: the right one is added beside it with
`_2` behind the name, and so on up to `_99`, and the report says which cell was edited.

### Where it is placed

The origin of a generated cell is the lower left corner of its first channel. `--at` gives the position of that point,
which has to be on the grid. Nothing checks what is around it. This and `--replace` need no free place, so they work in
a layout whose box is not known because a cell in it has no layout. A row is refused there.

Without a position, cells go in a row right of everything in the layout, in the order of the instances. The distance
is the largest spacing of all rules and vias that name a layer of the new cells, rounded up to the grid. Boxes this
far apart keep each of those rules, whatever is drawn at their edges. With the package of the format page it is 120
nm. M1 with `w=300n l=100n` has its origin at (170, 250) and covers (0, 0) to (440, 920). M2, a `pmos_low_vt` with
`w=300n l=150n`, begins at 560, so its origin is at (800, 320). A larger distance can be asked for, and a smaller one
is refused with the rule.

The report names the layers without a spacing rule to themselves, such as the well, and the rules that nothing checks.
It never says that the layout is clean.

### What is there already

An instance that has its cell is not placed again. For each one the report has two answers that do not depend on each
other.

What is in the cell, compared with what the instance asks for now:

| State | Meaning |
| --- | --- |
| `Current` | The cell that would be placed today, with or without a bulk contact |
| `SameTransistors` | Other shapes, and exactly the transistors that are asked for: device, width, length and number |
| `Changed` | Other transistors, or another cell of the design. Both are named |
| `Unknown` | It could not be compared, for example because the instance has no `l` any more |

What the cell is connected as:

| Check | Meaning |
| --- | --- |
| `Agrees` | Every transistor of the cell and every one of the instance has a counterpart, and each is among those of the other |
| `Undecided` | The comparison does not decide it, for example because the wires are missing |
| `Contradicted` | A transistor of the cell belongs to another instance, one of the instance is drawn elsewhere, or it is another cell |

Sizes do not count for the second one: a transistor whose `w` was changed in the schematic is still the one that was
placed for it. Each answer names what the comparison rests on (ADR 0007), because off a match a wrong label can cause
a contradiction too.

A small file can ask for a lot here, for example with many different sizes, or many placed cells that lie on each
other. So one call compares up to three limits: 2^20 shapes that are generated for it, 2^22 shapes and placed cells in
the cells that somebody edited, and 2^26 looks at a channel or a shape near the placed cells. Beyond them the answers
are `Unknown` and `Undecided` with that reason, and the exit code is 2 for an `Unknown`. Fewer instances in one call
stay below them.

A placed cell with the name of the instance that was not placed for it is not taken for its layout. The call is
refused. With `--replace` the named instances get the right cell where the old one was, with its orientation. A
`Current` cell stays, unless the call asks for the bulk contact that it lacks, or with `--no-tap` for none. The
wires stay as they are.

`--missing` places every instance that no record leads to. A layout can have some of them already, drawn by hand or
imported. So this is refused if the layout has a transistor that is not wholly in a cell with a record, or a channel
that is not understood, or if it cannot be extracted. It is refused as well if a cell that is recorded for one
instance is that of another one which has none, by its wires or because it is that block. Placing that one too would
follow a record that the drawing contradicts. It is refused too if that could not be checked for one of them. A
transistor in a cell whose instance is gone from the schematic can be that of a new instance, so the refusal names that
cell. Then the person names the instances.

### One step

The library, the cells, the layout view, what is replaced and the placed cells with their records are one transaction.
One undo takes all of it back, and one redo gives the same identifiers and records again.

### Merging two branches

A merge takes a layout and its schematic whole, maybe from different branches, and gives out identifiers again
([ADR 0008](0008-merging-branches.md)). A number is no evidence there, not even one that both branches have from their
common version, because an earlier merge can have put another instance in its place. A record of the result leads to the
instance of its name in the schematic of the result, with the new number, if one of the two branches shows that this
is the one:

- The branch of the schematic has the same placed cell in its layout, and its record leads to that instance.
- The other branch has the same placed cell in its layout, and its record leads to an instance that is the same as the
  one of the result in its name, cell, place and parameters.

Every other record is dropped and listed with the reason. If the layout and the schematic are both from ours, all
numbers stay, so nothing is dropped, and a record that led nowhere goes on doing so. `place-layout --instance <name>
--replace` records it again, at the same place.

Two layouts that differ only in where their records lead count as the same. So if one branch has recorded an instance
again that had been drawn anew, with the cell where it was, the layout can be taken from the other branch. The rules
above still find the new record, whichever branch is ours. That one of two layouts has a record and the other has none
is a difference.

### Probing

`probe` finds transistors by the comparison alone, as before. For an instance whose path has a record at each level,
the answer also has the placed cell, its box and the check. This is shown apart from the links and changes none of
them. If the record is contradicted, the exit code is 2. A shape on a layer that the comparison does not read can put
the box out of the range of coordinates. Then there is no box, and the check is `Undecided`. `lvs` does not read
records and does not mention them.

## Examples

| Before | What happens | After |
| --- | --- | --- |
| M1 = 12 placed as 20, record 12 | M1 is removed and drawn again as 25 | `Gone(12)`. `--missing` refuses, because the name M1 is taken |
| The same | M1 gets `w=2u` | `Changed`. With wires it still agrees |
| M1 and M2 placed, wired as each other | `probe --instance M1` | The transistor in the cell of M2, which is certain, and the record contradicted: connected as M2 |
| M1 and M2 alike and in parallel | `probe --instance M1` | Both transistors, not certain, and the cell of M1, which agrees |
| Ours has added MB = 12 and its layout, theirs MX = 12 | Files joined by hand: layout of ours, schematic of theirs | The names differ, so `Gone(12)` |
| M1 is wired as M2, and M2 has no cell | `place-layout --missing` | Refused: the cell of M1 can be the one that is missing |
| Ours has the layout of M1 = 12 | Theirs has moved M1 in the schematic, and has no layout | The merge drops the record: M1 differs, and nothing of theirs has the placed cell |

## Alternatives

- **The name of the instance instead of its identifier.** It would lead to a new instance that has got the old name.
  Issue #141 rules it out as well.
- **No record, and only the name of the placed cell.** A name says nothing about who gave it: a layout that was drawn
  by hand often uses the same names.
- **Trusting the record in `probe`.** After any edit of the wires it could name the wrong transistor with nothing to
  show it.
- **A record in both views, or a table beside them.** Two places can disagree, and a table is one more file that every
  edit and merge has to keep right.
- **Refusing to open a project with a record that leads nowhere.** Removing an instance from a schematic would need an
  edit of the layout, which can be the work of somebody else.
- **One placed cell for each finger or copy.** An instance would have several cells, and the fingers could not share
  diffusion.
- **Drawing the shapes in the layout itself.** Then nothing marks what belongs to one transistor, and equal ones are
  drawn again each time.
- **Names from the parameters,** such as `nmos_w300_l100`. They are easier to read, and another version of the
  generator would have to overwrite the cell or stop.
- **Overwriting an edited cell,** or using it. One loses work, and the other places something that nobody asked for.
- **Leaving out the bulk contact where the package has none.** The layout would lack a connection without a word about
  it.

## Consequences and open points

- In files that were merged by hand, one number and one name can both stand for different instances. Then the record
  leads to the wrong one, and only the comparison can show it. `siliconcraft-cli merge` does not have this case.
- The second rule for merging takes an instance for the same if somebody removed it and drew it again with the same
  name, device, place and parameters.
- The merge drops more than it would have to. A layout that has lost a record in a merge counts as changed in the next
  one.
- Nobody is told when loading clears a record. The layout then differs from the file until the next save, and a merge
  can report that file as one that is in none of the versions.
- `Agrees` is said for each instance alone. Two alike in parallel whose cells changed places both agree, because the
  drawing is the same either way.
- `SameTransistors` compares transistors only. It does not see a missing contact or a wire that was drawn in the cell.
- A generated cell is shared, so an edit of it changes every transistor that uses it. The next call says so.
- `w` and `l` are read as metres. A package whose models read them in another unit gives sizes that the limits of the
  device refuse, if it has limits. A package that does not name its finger count although `w` is the width of all
  fingers gives a transistor that `lvs` finds too wide.
- Copies of `m` and fingers are channels of their own in a layout, so `lvs` and `probe` need `--merge` for them.
- The distance keeps the rules of the package. A rule that the package only describes is not in it.
- The CLI has no undo. A finished command can only be taken back with Git.
- With the package of the IHP SG13G2 process, only NMOS transistors without a bulk contact can be generated.
- Not there yet: a tool of the MCP server (DESIGN_SPEC.md names it `layout.place_pcell`), leading from a placed cell
  to its instance, showing the records in the window, recording a cell that is drawn already, matched pairs, and rings
  around several devices.
