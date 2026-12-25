# ADR 0007: Cross-probing between schematic and layout

- Status: accepted
- Date: 2026-12-24
- Spec: DESIGN_SPEC.md §4.1, §4.2, §6.2 (DB-007), §13.2
- Code: `crates/lvs/src/correspond.rs` for the links, `crates/engine/src/cross_probe.rs` for the lookups,
  `crates/schematic/src/naming.rs` for the names, and `apps/cli/src/probe.rs`

## Decision

The link between a schematic instance and its place in the layout is worked out from a comparison of the two,
and nothing is stored. `Session::cross_probe` extracts the transistors of the layout, makes the netlist of
the schematic and compares them once. Every lookup after that reads the result, in either direction.

No command places a layout for a schematic instance today. `PlaceInstance` takes no such instance, and nothing
but tests calls the generators in `crates/pcell`. A stored link would have no one to write it truthfully. So
the wish to record a link when a layout is generated or placed is still open. See
[below](#when-a-link-is-stored-later) for what it needs.

Amended on 2026-12-25 by [ADR 0010](0010-layout-of-an-instance.md): `place-layout` places the layout of an instance
and records which one it is for. The links of this record are still worked out from the comparison alone. An answer
about an instance also has the placed cell that the record leads to, with what the comparison says about it.

### What a link is

A link is a group of transistors, or of nets, on both sides. It is read from the comparison before the
comparison chooses any pair. Every possible pairing keeps each object in its group. So:

- One on each side means that no other pair is possible.
- A larger group is listed as a whole. The comparison cannot tell its members apart, and that is all it says.
  It does not say that they can be exchanged, and groups depend on each other.
- The mapping in `LvsReport` is one possible pairing with arbitrary choices in symmetric parts. It is never used
  for a link.

Transistors that were merged before the comparison are one member of a group, with all of their names. Which
finger belongs to which of several merged instances is not known, and the answer does not claim it.

Members are counted in channels. A drawn gate finger is one channel. An instance stands for as many as its width has
fingers, times `m`, its own and that of the blocks around it. The comparison splits the width into those fingers first.
So an instance with `ng=2` and its two fingers are a group of two against one, which only a merge turns into one against
one. A merge can hide a finger that is missing, because the group is one against one then as well. So off a match an
answer says that it lists all channels of an instance only if both sides of each of its groups have as many. With the
basis `Connections` the members of a group can be on different nets, and a finger too many on one doesn't stand for one
that is missing on another. There every member of both sides needs the same number. On a match none is missing. If the
merge added widths, the number of channels in the schematic is not known: the comparison asked for the total width and
not for a number of fingers.

### What a link rests on

Every answer names its basis and the number of places in the layout that were not understood.

| Basis | When | What it says |
| --- | --- | --- |
| `Match` | The two match | Everything that LVS compares agrees |
| `ExceptPorts` | They match but for ports or global nets that one side lacks | A label is missing. Values and models still tell transistors apart |
| `Connections` | The connections are the same, and values or models differ | Values never tell members of a group apart, because the wrong one may be the one that was drawn |
| `NamedNets` | Everything else, such as a layout that is half drawn | Only transistors whose nets have a trusted name on both sides are linked |

A name is trusted if labels of the layout have it, the schematic has it, and nothing speaks against it: no net
with that label has another name too, and the comparison did not find it in another place. All nets with the
label count, not the first one alone. For example, if the drains of two transistors are both labelled `OUT` by
mistake, the extraction gives the name to one of them, and pairing by names could lead to the wrong transistor.
`0` and `gnd` in any case are one name, that of the ground: a net with both has one name, and if they are on two
nets, one name is on several nets.

For the first three, a port whose labels contradict each other is not used to tell nets apart.

An answer is certain only with the basis `Match`, no place that was not understood, and one on each side. A
block is certain too if each of its groups lies wholly in it and has as many members on both sides. Several
devices of a PDK can share a model, and only models are compared. So each group also needs as many channels of each
PDK device on both sides, as many transistors if the number of channels is not known, and none that was merged from
different ones.

### When there is no counterpart

- `NoneOfModel` is "not drawn", or "extra" from the layout. It is only said if no finding can hide a transistor.
- `NoneConnectedAlike`: transistors of the model are drawn, and none has these connections. This is not called
  "not drawn", because one of them may be the transistor with a wrong wire. They are counted before any merge.
- `NotExtracted`: the PDK does not say how the device looks in a layout.
- `NotCompared`: a piece of metal or a wire without a transistor or port.
- `Undetermined`: everything else. A net never gets a proven "none".

### Places

A place in the layout is the `PlacedShape` of `crates/connectivity`: the placements from the top with the
column and row of an array, then the shape. A shape id alone names a shape in a cell and not one placement of
it, which is why the earlier stub `layout_counterparts` could not work. A place in the schematic is a path of
instance ids, and a net is a name in the schematic at a path. A net that is a port of its cell belongs to the
net outside, so answers give the outermost place.

Boxes are in the coordinates of the top layout and exact. The box of a transistor is its channel, which
extraction knows exactly, and not an outline of the device. The box of a net is around what conducts, without
the parts of a shape that are on another net. A port of the layout view that is on no net of its own, because no
label puts it on one or because that net is shorted and has another name, is given by its name and without a place.
A source and a tap that abuts it are one net if the PDK says that such a tap counts. The net of the bulk is that net.

### When an answer is out of date

A comparison belongs to one session and one revision. Any edit in any cell, an undo and a redo give the design a
new revision, and then every lookup is refused with both revisions. Nothing is followed and nothing is compared
again without being asked. Saving keeps the revision. After an undo to the same contents the lookup is refused
all the same: a comparison of the contents would need a complete list of what the answer depends on, and one
forgotten input would give a wrong answer.

## Alternatives considered

- **A field in the layout with the schematic instance.** Nothing writes it today, and a layout that is drawn by
  hand or imported from GDSII would have none. It would still have to be checked against the drawing.
  (Since ADR 0010 there is such a field. It is checked, and it is no source of links.)
- **Pairs from the mapping of the LVS report.** Simple, but a guess wherever two transistors are alike, and it
  looks like a proof.
- **Names of layout cells that match the names of instances.** The hierarchies of the two sides may differ, and
  a name says nothing about what is drawn.
- **Answers for a match only.** Then a layout has no answer while it is being drawn, which is when it is needed.
- **A comparison for each question.** Simple to keep up to date, but slow in a large design, and an edit between
  two questions would go unnoticed.

## When a link is stored later

ADR 0010 has done this on 2026-12-25, under these conditions. A command that places a layout for an instance could
record it. The conditions that follow from the above:

- The field is optional and absent when it is not used, so that projects without it keep their files.
- It holds an instance id and never a name, because ids are never used again.
- It is written in the transaction that places the layout, so that undo removes both.
- It is dropped when the layout is copied to another cell. GDSII cannot carry it.
- An older version refuses a project with a field that it does not know, as it does for abstracts (ADR 0005).
- It says what was meant and not what is drawn. Each use checks it against the comparison.

## Consequences and open points

- Links lead to transistors and nets. A placed layout cell cannot be asked for as a whole, and is never given as
  the counterpart of a schematic block. The path of each shape shows the placed cells. Since ADR 0010 the cell that was
  placed for an instance is shown beside its links.
- Resistors, capacitors and other devices that LVS does not recognise have no counterpart. A schematic with one
  of them never matches, so all its links have the basis `NamedNets`.
- A schematic that cannot be netlisted, or a layout that cannot be extracted, has no answers at all.
- One case of the first is a schematic with a net or a port called `0` or `gnd` in any of its cells, because a simulator
  would connect it to the ground of every other cell. So a supply that is labelled `gnd` in the layout has another name
  in the schematic, such as `VSS`. It is linked if the connections agree, and has no counterpart if only names are
  left. For the same reason a probe never meets the ports in `LvsReport::ground_ports`, which are called `gnd` and are
  on another net. A comparison with a netlist from a file can.
- Links follow labels where the two sides do not match. A transistor that is wired exactly like another one is
  taken for that one.
- A comparison keeps the whole extraction in memory, and an index of the layout. A window that uses it should hold
  one.
- One question can list very many transistors under one polygon or in one cell with as many placed cells. So the shapes
  of a channel are looked up in an index of the placed cells and of the pieces of each polygon, and not searched for in
  the whole layout again for each transistor.
- There is no schematic window yet, and the MCP server does not offer the lookups. Both can use the same calls.
