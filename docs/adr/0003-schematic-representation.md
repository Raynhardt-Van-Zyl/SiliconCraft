# ADR 0003: Schematic representation

- Status: accepted
- Date: 2026-12-22
- Spec: DESIGN_SPEC.md §4.1, §6 (DB-001, DB-007, DB-008, DB-010), §12.2
- Code: `crates/schematic`, `crates/engine/src/schematics.rs` for the edits, and
  `crates/database/src/hierarchy.rs` for what a schematic draws

## Decision

Schematics and symbols use the records the database already has. There is no new record and no new
field, `SCHEMA_VERSION` stays 1, and `crates/storage` does not change.

### Shapes

In views of kind `schematic` and `symbol`, `Shape::layer` says what a shape is. The view kind gives the
number its meaning, so it is not a layer of the PDK, even if a PDK declares the same number. The numbers
are high so that a mix-up is easy to see in a project file.

| Item | Layer | Geometry | In |
| --- | --- | --- | --- |
| Wire | 4000000001 | `path` of two points on a horizontal or vertical line, width 10, `half_width` ends | schematic |
| Junction dot | 4000000002 | `rect` whose corners are one point | schematic |
| Net label | 4000000003 | `label` at a point on the net, with the net's name | schematic |
| Symbol pin | 4000000004 | `label` at the pin, with the name of its port | symbol |
| Graphic | 4000000005 | anything, text included; it is drawn and has no other meaning | both |

Every other layer in these views is refused, and so is other geometry on these layers and a shape with
`net` set. A net set there could join wires with nothing in the drawing to show it. `Item` in
`crates/schematic` is the only encoder and decoder.

A wire is one straight segment, so "the end of a wire" means one thing. A bend is two wires. The width
has no electrical meaning: bounds, picking and triangles need a path with an outline.

### Ports and nets

A port is a `Port` record in the schematic view and one with the same name in the symbol view. The
record gives the name, the direction and, by its id, the order. A label with the name of the port shows
which net it is on. The `Net` record that a port must have has the same name as the port. Other net
records mean nothing, and a net marked `global` is refused.

Power and ground are ports with the directions `supply` and `ground`. Nothing connects by its name across
cells.

Nets are worked out from the drawing each time and never stored (DB-007). A net connects at wire ends,
junction dots and instance pins, and nowhere else, so two wires that only cross stay apart. A label is
none of these: it names the one piece of net it is on, and one on a crossing that does not connect
names neither wire.

A net without a label or port gets a name made of ids: `_n31_Y` for pin `Y` of instance 31, `_w8` for
wire 8. Ids are never reused (ADR 0001), so a saved name can stop existing but never means another pin or
wire. It goes with its pin: when an edit connects the pin somewhere else, the name is on that net. What
must stay with one net needs a label. Labels and schematic ports cannot start with `_`.
Amended on 2026-12-24 by [ADR 0008](0008-merging-branches.md): a merge of two branches can give objects of one branch
new ids, and with them such nets new names. A name saved on that branch can then mean another pin. The merge lists
the new ids.

### Names

Labels, ports, symbol pins and instances have 1 to 128 ASCII letters, digits and underscores. The rule
can be widened later without breaking a project, and could not be narrowed. Names with an index, such as
`d[3]`, and instance arrays are refused until buses are defined.

### Instances and devices

An instance shows the symbol of its cell and goes down into the schematic of its cell. So a schematic view
draws symbols: `Database::flatten` and `Database::bounding_box` use the symbol view for an instance in
a schematic, and `Database::hierarchy` still follows schematics.

A cell with a schematic is a subcircuit. A primitive device is a cell with a symbol and no schematic, and
its name is exactly the name of the device in the PDK. The element letter, the model, the terminal order
and the parameters are not stored in the design. They come from a table that the caller gives to
`to_netlist`. The engine builds it with `device_table` from the package in the technology lock. Instance
parameters are the `parameters` of the `Instance` record.

An instance must set every parameter of its device, except `m` and those that the package lists in
`optional_parameters`. A package without that list needs all of them set. That is strict, because the
model would fill in a forgotten width without a word, and an instance can always set the parameter. The
list can be left out, so older packages stay valid and keep their digest.

The cells of the devices are in a library that has the name of the PDK in the technology lock. The first
use of a device makes its cell and a default symbol, and the library if there is none, in the transaction
that places the instance. A device cell that is there already is used if it has no schematic and its pins
have exactly the names of the terminals. It is never rewritten, so its symbol can be redrawn. A cell with
a schematic cannot get the name of a device, or of a subcircuit that a device uses from the model library,
in any case, because both would be in the netlist. The model library itself is not read, so another name
in it is not noticed.

No command changes a technology lock. Amended on 2026-12-24: a project without one can get one later. The names of
its cells are then compared with the devices first, so that the rules above hold as in a project that had the package
from the start. A cell that already fits a device stands for it. If a lock is changed by hand, the device cells stay as they are and the
model, the terminal order and the parameters come from the new package. A device that the new package does
not have, or that has other terminal names, is refused when it is netlisted or placed. A device that keeps
its name and terminals but changes its kind keeps its old symbol, and nothing reports that.

### Edits

The session tries each edit on a copy of the design. `check_edit` compares the nets of the two, and the
edit is committed only if it connected what was asked for. The database and the commands know nothing of
schematics, so a transaction without these checks can store any drawing. The readers refuse what they
cannot read, and removing it is always possible.

- **Touching.** A wire connects what is at its two ends, and running over anything else is refused. A
  placed or moved instance may not touch anything, unless the caller asks for that. A move leaves wires
  and labels in place.
- **Drawing over.** A wire may not lie along another one, so removing a wire removes what it shows.
- **Faults.** An edit may not add a fault that stops a netlist: two names on one net, names that differ
  only in case, a net named as ground, or a label or dot that does nothing. A fault that was there before
  does not block other edits.
- **Names of parts.** An instance or a cell cannot be renamed. So an instance is not placed if its netlist
  line would have the name of another one, as `1` and `M1` do on transistors, if two cells under the
  schematic would be subcircuits with one name, or if a cell that it brings has a name that no netlist
  takes.
- **Dots.** A dot is stored wherever a new wire makes a joint that needs one to be seen. These are nodes
  already, so the dots change no net. A dot that a move or a removal leaves without effect goes in the
  same step. A label that would lose its net refuses the edit.
- **Ports.** A port is made with its net record and, if the net has no such label yet, a label. The net
  record stays when the port is removed. A port that comes back is the last one in the order.
- **Symbols.** A generated symbol replaces another one only on request, and only if every schematic that
  places the cell keeps exactly its connections. Pins are placed by the number of ports, so a new port can
  move others. The instances must then be removed first.

## Alternatives considered

- **New records for wires, dots and pins:** clearer types, but every project file, the storage format and
  each editing command would need a second kind of shape, and a new schema version.
- **Layers the PDK reserves for schematics:** a schematic would then change meaning with the PDK.
- **Wires with several points:** fewer shapes, but it is unclear whether a point in the middle of a
  straight stretch is an end that connects.
- **Connected nets stored with the wires:** faster to read, but the stored nets could disagree with the
  drawing.
- **The model and terminal order stored with the device cell:** a design would keep the values of an
  older PDK version than its technology lock names.
- **A read-only library of devices made from the package:** it could not take the devices of a later
  version, and a symbol in it could not be redrawn.
- **A `required` list in the package:** a parameter that the author forgot to list would silently get the
  default of the model. One that is missing from `optional_parameters` is asked for.
- **Edits that connect whatever they touch:** fewer refusals, but a short would look like any other wire.
- **Names of unnamed nets made of instance names, such as `_X1_Y`:** easier to read, but after a rename the
  same name could mean the pin of another instance.

## Consequences and open points

- Changing a layer number, the geometry of an item or the connection rule changes what saved projects mean.
  It needs a new schema version and a migration.
- A layout tool must check the view kind before it reads a layer number. The layout, DRC and GDSII code
  does.
- Moving the pins of a symbol opens nets in the schematics that place it, without an edit there. The session
  refuses to do that when it generates a symbol, and a transaction without its checks can.
- Wires closer than 5 units to the coordinate limits connect exactly, but their drawn width does not fit, so
  bounding boxes of such a view are refused.
- A PDK package gives no unit for a parameter, so values are written as they are given.
- Still to be decided: buses and arrays, a marker for pins that are open on purpose, waivers for ERC
  violations, global nets and sources for testbenches. What links a schematic instance to its place in the
  layout is in [ADR 0007](0007-cross-probing.md).
