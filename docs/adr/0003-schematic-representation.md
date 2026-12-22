# ADR 0003: Schematic representation

- Status: accepted
- Date: 2026-12-22
- Spec: DESIGN_SPEC.md §4.1, §6 (DB-001, DB-007, DB-008, DB-010), §12.2
- Code: `crates/schematic`, and `crates/database/src/hierarchy.rs` for what a schematic draws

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
`to_netlist`, to be built from the PDK package in the technology lock. Instance parameters are the
`parameters` of the `Instance` record.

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
- **Names of unnamed nets made of instance names, such as `_X1_Y`:** easier to read, but after a rename the
  same name could mean the pin of another instance.

## Consequences and open points

- Changing a layer number, the geometry of an item or the connection rule changes what saved projects mean.
  It needs a new schema version and a migration.
- A layout tool must check the view kind before it reads a layer number. The layout, DRC and GDSII code
  does.
- Moving the pins of a symbol opens nets in the schematics that place it, without an edit there.
- Wires closer than 5 units to the coordinate limits connect exactly, but their drawn width does not fit, so
  bounding boxes of such a view are refused.
- Still to be decided: buses and arrays, a marker for pins that are open on purpose, global nets, sources
  for testbenches, a link from schematic instances to layout shapes, and which parameters of a device an
  instance must set, because a PDK package lists their names only.
