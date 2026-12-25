# ADR 0009: Capacitance of the wires of a layout

- Status: accepted
- Date: 2026-12-24
- Spec: DESIGN_SPEC.md §4.4, §8.2, §12.1
- Code: `crates/pdk/src/parasitics.rs` for the declared values, `crates/pex/src/extract.rs` for the calculation,
  `crates/engine/src/parasitics.rs` for the names, the file and the simulation, and `apps/cli/src/pex.rs`

## Decision

The first extraction gives every net of a layout one capacitor to the substrate. The resistance of wires is refused,
and coupling between wires is not calculated. The command `pex` lists the values and writes them as SPEF.
`simulate --parasitics` adds them to the circuit of a drawn cell.

### What is calculated

A package declares two values for a layer, in aF per um2 of area and in aF per um of outline. For each net and layer,

```text
C = area × area value + edge × edge value
```

The area and the edge are those of the merged layer. Shapes that overlap, abut or are drawn twice count once, and how a wire
is divided into shapes makes no difference. All of it is in whole numbers, and nothing is rounded. The outline counts on all
sides, ends and holes, as LEF defines it for `EDGECAPACITANCE`.

With the made-up values of the example package, which are 40 and 40 for metal1:

| Wire | Area | Edge | Value |
| --- | --- | --- | --- |
| metal1 `[0, 0, 1000, 100]` | 100,000 nm2 | 2,200 nm | 0.092 fF |
| Gate `[0, -200, 130, 1200]` over active `[-300, 0, 430, 1000]`, with 100 and 50 | 52,000 nm2 | 1,060 nm | 0.0582 fF |

The part of a gate over active belongs to the transistor, whose model has its capacitance. So of a gate only the area outside
active counts, and the outline whose inner side is outside active. The line where a gate enters active is no edge. Source,
drain and taps count nothing, because their junctions belong to the model. Contacts, vias and wells count nothing.

### Why the edge of a gate is right

Let W be the wire of a net outside active, H its part over active and M both together. A is the outline of M beside W, B is the
one beside H, and I is the line between W and H. Then W has the outline A + I, M has A + B and H has B + I. A is wanted, and
W + M − H is 2A. The three outlines are measured on merged layers, so A is exact for every shape. No rule about how a gate
crosses active is needed.

### Why the number is no bound

The number takes each wire as if it were alone above the substrate. The real capacitance can be higher, because wires beside,
over and under a wire add coupling. It can also be lower, because such wires take a part of the field to the substrate away, and
because two layers of one net above each other both count in full. So **it is neither an upper nor a lower bound**, and no text
may call it one. Every report, the JSON and the header of the file say this in the same sentence, a constant of the engine.
They also name the source of the values, and what is missing from them.

The report shows for each wire how much of its area has another conductor over or under it. That is a hint and changes no value.
Nothing measures how close the wires beside it are.

### Which net a value belongs to

Only a comparison of the layout with its schematic tells which net of the circuit a wire is. So a file and a simulation
need a layout that matches, with nothing that was not understood. The whole mapping of the comparison is used. Its pairs
are a choice where the circuit is symmetric, but together they make the circuit of the layout. A tested invariant is that
the schematic with its capacitors matches the circuit of the layout with the same capacitors.

Nets that the comparison does not tell apart are listed with the words that their values *may be* exchanged. It doesn't say that
this makes no difference. If a parameter was ignored or widths were merged, it can make one, and the report adds that.

Without a match the table is still shown, with the labels of the layout as names and the reason in the first line. The exit code
is 2, no file is written, and `simulate --parasitics` refuses. The number of a net in the extraction depends on the order of the
shapes, so a net without a label is shown by its place.

### A layer without a value

Such a layer makes the sum of each net on it unknown, not smaller. The report shows no sum for these nets and lists the layer with
its area. It stops the file and the simulation if a net of the schematic is on it. A piece of metal that belongs to no net of the
schematic stops nothing and is listed.

A layer that is no conductor and belongs to no device takes no part in the comparison either. If the layout has shapes on one, the
report, the header of the file and the report of a simulation name it.

### The other end of the capacitors

It is the net that the substrate is on, because the layout says so, and not node 0. In a testbench where that net is not at 0 V
the difference is real: a capacitor to node 0 would show a wrong current in the supply. The capacitor of that net itself would have
both ends on it, so it is shown and not added. The report marks that net without a match too. A p-type well is one piece of silicon
with the substrate, so its tap says which net this is if the substrate has none of its own. If no net of the schematic is that
of the substrate, node 0 is all there is, and the report says so. A wire above a well really has its capacitance to the well,
which usually is on a supply. It is taken to the substrate all the same. Delays barely depend on that and supply currents do, so
the reports say that these are not right.

### Why resistance waits

- The package format has no sheet resistance, resistance of cuts, correction of the width and temperature.
- A wire has to be divided into resistors, at bends, branches and vias. Each rule for that gives other numbers.
- A layout does not say where on its wire a pin is. The schematic names nets and no places.

So `Mode::ResistanceCapacitance` is refused with these reasons, and every report says that wires have no resistance.

### Values of real processes

SiliconCraft contains no values of a process. The example package has made-up round ones and says so in its `source`. The package
that `build-pdk` makes for IHP SG13G2 declares none, so `pex` refuses it. The LEF file of that PDK has values for its seven
metals. But the builder does not read that file, the file does not say which condition they are for, and it has none for the gate.

## Alternatives considered

- **An upper bound,** such as the full plate to every neighbour. It needs values for each pair of layers, and spacing. A number
  that is far too high helps nobody who asks how much slower a cell is.
- **Coupling between layers from the overlap.** The overlap is known. But what a plate between two layers adds has to be taken away
  from the capacitance to the substrate, and a package would need values for each stack. Then neighbours in one layer, which matter
  more in most cells, would still be missing without a word.
- **Names from labels when the layout does not match.** Two swapped labels would put each value on the wrong net, in a simulation
  that looks normal.
- **Leaving out layers without a value.** The sum would look complete.
- **A corner for each value.** No format that a public PDK ships has them for this model. `source` says which condition the values are
  for, and the reports say that all corners use the same.

## Consequences and open points

- A simulation shows the delay that the wires add against the substrate. It shows no crosstalk and no drop along a wire.
- The capacitance of the junctions of source and drain is only in a simulation if the schematic gives `ad`, `as`, `pd` and `ps`, or
  if the model works them out. The reports count the transistors that lack one of them. A schematic that gives them matches only if
  the comparison ignores them, with `--ignore ad` and `--ignore pd`, because a layout extraction does not measure them yet.
- The circuit of the cell is flat in such a simulation. A device below the cell has another name in ngspice, and a `.save` card with
  the old one is refused with the new one.
- The time and the memory follow the number of rectangles. One supply net of 400,000 rectangles in columns at different heights,
  with 200,000 small nets beside it, is a million rectangles. On a laptop that other programs kept busy, the search for its nets
  took 1.6 s of processor time and the wires took 4 s, or 5 to 8 s by the clock. The most memory was 0.6 GiB with the nets and the
  design. From 0.8 to 1.6 million rectangles, 3 s became 6 s and 0.5 GiB became 1 GiB. A larger layout is refused by the search for
  the nets, above 2^21 rectangles and labels with each cut counted twice. The ignored test `a_million_rectangles_in_seconds`
  prints the times.
- `overlapped_nm2` needs the layers on top of each other, which can have far more rectangles than the layout. Beyond 2^22 it is
  not measured, the report says so, and the values are not affected.
- Results have not been compared with a field solver or another extraction tool. The values of simple wires are those of a
  calculation by hand. The areas and outlines of the 84 standard cells of IHP SG13G2 were those of a separate calculation on a
  grid, with made-up values.
- Open: values from the LEF files of a PDK, coupling, resistance, sizes of junctions from the layout, and an MCP tool.
