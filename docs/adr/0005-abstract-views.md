# ADR 0005: Abstract views

- Status: accepted
- Date: 2026-12-23
- Spec: DESIGN_SPEC.md §6.1, §8, §12.1, §12.2
- Code: `crates/database/src/abstracts.rs`, `crates/formats/src/lef.rs` for the LEF reader and writer,
  and `crates/engine/src/lef.rs` for import and export

## Decision

The abstract of a cell is its view of kind `abstract`: the outline, the pins with their metal, and the areas
that the cell blocks. It uses the shapes, nets and ports that every view has, and one optional record for
what these cannot say.

### Shapes

- A shape with a net is metal of the pin on that net.
- A shape without a net is an area that the cell blocks on its layer (LEF `OBS`).

Layers are those of the PDK, as in a layout. Code that takes an abstract for a layout would read the blocked
areas as metal, so nothing may treat the two kinds of view alike.

A pin is a port and a net of the same name, with only that port on it. The direction of the port is `supply`
for a pin with `USE POWER` and `ground` for `USE GROUND`. Otherwise it is the direction of the pin.

### Coordinates

An abstract uses the coordinates of the layout of its cell. So the two can be compared shape by shape, and
one placement transform serves both.

LEF gives an `ORIGIN` O and, optionally, a layout structure with a point F (`FOREIGN`). For a coordinate M in
the file, `M + O` is its place in a cell whose lower left corner is at (0, 0), and `M + O + F` is its place
in the layout structure. The importer stores the second, and the outline starts at F.

The lower left corner of the outline is what lands on the placement point of a cell. For a cell that is not
turned, the offset of its instance is the placement point minus that corner. Example:

```
FOREIGN INV -0.23 -0.23 ;  ORIGIN 0.23 0.23 ;  SIZE 1.38 BY 2.72 ;  RECT -0.23 0 1.15 0.1 ;
```

The rectangle is stored as (-230, 0) to (1150, 100) and the outline as (-230, -230) to (1150, 2490). Placed at
(10000, 20000), the offset is (10230, 20230) and the rectangle is at (10000, 20230) to (11380, 20330).

A file without `FOREIGN` does not say where the layout is. The coordinates then stay as they are and the
outline starts at -O. The same holds for a `FOREIGN` without a point beside an `ORIGIN` that is not 0 0,
because programs disagree on whether the layout then starts at the corner of the cell or at its own origin.
Such an abstract is refused for a cell with a layout, unless its outline starts at (0, 0).

`ORIGIN` itself is not stored. Two files that write the same cell with another `ORIGIN` give the same view.

### The record

`CellView::abstract_info` has the outline, the name of the layout structure, the class, the symmetry, the
sites, the attributes of pins that their port does not have, and the `PORT` blocks. In a project file it is
the member `abstract` at the end of the view, and it is left out of a view that has none.

`SCHEMA_VERSION` stays 1, because a design without abstracts keeps the files it had. An earlier version of
SiliconCraft refuses a project with an abstract and names the file and the member. It cannot drop the record
by saving the project.

A LEF pin can have several `PORT` blocks: a router may use each of them, but may not use the cell to get from
one to the other. All shapes of a pin are on its one net, and the record lists the shapes outside the first
block with the number of their block. Removing a shape, or putting it on another net, removes its entry.

### Technology

The technology part of a LEF file is counted in the report and is neither applied nor compared. The PDK
package is the one source of technology (§8). A comparison would also mislead: a LEF `WIDTH` is the default
width of a wire and not the smallest one that is allowed.

## Alternatives

- **A layer of its own for the outline and the blocked areas**, as schematics have for their items. The
  blocked areas are on PDK layers, so each of them would need a second layer.
- **One net for each `PORT` block.** Every user of a net would have to know that several are one pin.
- **Joining the `PORT` blocks of a pin.** That loses what the file says about the pin, and an exported file
  would allow connections that the original did not.
- **Keeping the coordinates of the file and storing `ORIGIN`.** Every use would have to apply it, and a
  forgotten one gives a cell that is shifted by a fraction of a micrometre.

## Not decided here

How a router, a placer or LVS uses an abstract, and how an abstract is made from a layout. The meaning of the
LEF statements was written down from knowledge of the format and has not been checked against the published
reference text or another program.
