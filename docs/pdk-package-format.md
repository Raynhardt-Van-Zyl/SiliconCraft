# Installed PDK package format

An installed package directory holds `pdk.toml`, `layers.toml` and any accompanying package files.
`siliconcraft_pdk::load` reads one directory. `list_installed` discovers packages stored as
`<root>/<name>/<version>`, using the exact name and version declared in `pdk.toml`.

The examples on this page form one complete package. Each block starts with its file name. The process
and all its numbers are made up. A test loads the package from this page. `siliconcraft-cli build-pdk` writes a package
for a real process, [IHP SG13G2](ihp-sg13g2.md).

## Package metadata

```toml
# pdk.toml
schema = 1
name = "example"
version = "1.0.0"
process = "Example process"
grid_nm = 5
rules_file = "rules.toml"
vias_file = "vias.toml"
devices_file = "devices.toml"
corners_file = "corners.toml"
parasitics_file = "parasitics.toml"
```

Name and version are directory names. The manufacturing grid is a positive integer in nanometres.
The loader marks this schema experimental.

The five `_file` settings are optional and accept only the names shown. A package file that `pdk.toml`
doesn't name is hashed but not interpreted. `devices.toml`, `corners.toml` and `parasitics.toml` may each have up to
1 MiB (1,048,576 bytes), because parsing takes far more memory than the text.

## Physical layers

```toml
# layers.toml
[[layers]]
id = 1
name = "active"
gds_layer = 1
gds_datatype = 0
purpose = "drawing"
conducting = true

[[layers]]
id = 2
name = "gate"
gds_layer = 2
gds_datatype = 0
purpose = "drawing"
conducting = true

[[layers]]
id = 3
name = "nplus"
gds_layer = 3
gds_datatype = 0
purpose = "drawing"
conducting = false

[[layers]]
id = 4
name = "pplus"
gds_layer = 4
gds_datatype = 0
purpose = "drawing"
conducting = false

[[layers]]
id = 5
name = "nwell"
gds_layer = 5
gds_datatype = 0
purpose = "drawing"
conducting = false

[[layers]]
id = 6
name = "low_vt"
gds_layer = 6
gds_datatype = 0
purpose = "marker"
conducting = false

[[layers]]
id = 10
name = "contact"
gds_layer = 10
gds_datatype = 0
purpose = "drawing"
conducting = false

[[layers]]
id = 11
name = "metal1"
gds_layer = 11
gds_datatype = 0
purpose = "drawing"
conducting = true

[[layers]]
id = 12
name = "via1"
gds_layer = 12
gds_datatype = 0
purpose = "drawing"
conducting = false

[[layers]]
id = 13
name = "metal2"
gds_layer = 13
gds_datatype = 0
purpose = "drawing"
conducting = true

[[layers]]
id = 14
name = "metal1_pin"
gds_layer = 11
gds_datatype = 1
purpose = "pin"
conducting = false
conductor = 11

[[layers]]
id = 15
name = "metal1_label"
gds_layer = 11
gds_datatype = 2
purpose = "label"
conducting = false
conductor = 11
```

Each `[[layers]]` entry has a unique native ID, exact name and GDS layer and datatype pair. Purpose
is one of `drawing`, `pin`, `label`, `blockage`, `fill` or `marker`. Layer lookups use the exact name
or GDS pair. The list retains the authored order.
GDS layer and datatype numbers are 0 to 65535, the 16 bits that a GDSII record holds. For labels, the
datatype is the text type. An export that keeps to the limits of the Release 6 manual
(`--gds-limits release-6`) accepts only 0 to 63.

### Labels and pins on their own layers

Many processes put net names on a text layer and pin shapes on a pin layer, apart from the layer that the metal is
drawn on. `conductor` says which metal such a layer belongs to, as for `metal1_pin` and `metal1_label` above. The
field is optional. Its value is the native ID of one layer. Several layers may name the same metal, and their order
in the file doesn't matter. No link is ever guessed from layer names or GDS numbers.

**Labels.** A label on the layer names the net of its `conductor` at the label's position, exactly as if it stood on
the metal's own layer. Labels on both layers count the same. Metal that is only near the label, or on another layer at
the same place, gets no name from it.

**Pin shapes.** A shape with area on the layer, whichever of the two purposes the layer has, marks metal that is
drawn on `conductor`. It has to lie wholly on that metal, which may be several shapes, also of other cells. It is
**never read as metal itself**: it joins nothing and gives no name. Where the metal is missing, `nets` and `lvs`
report the pin with the lowest, then leftmost place without metal. There can be more such places. If the process
makes metal from pin shapes too, draw them on the metal's layer as well. Like metal, a pin shape has to be Manhattan,
or both commands stop with an error that names it.

With metal1 `[0, 0, 10, 10]` and `[20, 0, 30, 10]`:

| Pin on `metal1_pin` | Result |
| --- | --- |
| `[2, 2, 8, 8]` or `[0, 0, 10, 10]` | on metal |
| `[0, 0, 11, 10]` | no metal at (10, 0) |
| `[0, 0, 30, 10]` | no metal at (10, 0), and the two pieces of metal stay two nets |
| `[10, 0, 20, 10]`, which only touches metal | no metal at (10, 0) |

**A wrong link gives wrong names, and nothing can report that.** Leave the field out for a text layer that holds
names for several metals, or if you don't know which metal it belongs to. Labels there are then reported as naming
nothing, which is safe.

A package is refused if a layer with `conductor`

- has a purpose other than `pin` or `label`, or has `conducting = true`. Shapes on a conducting pin layer are
  conductors of their own, on nets apart from the metal's.
- names itself, an unknown layer, or a layer that has a `conductor` itself.
- names a layer that doesn't conduct, or whose purpose isn't `drawing`.
- is the cut layer of a via, or names one.

DRC, the generators, display and GDSII import and export don't use the field. Declare a rule if pins need a margin of
metal around them. A GDSII import or export needs a mapping for each of these layers, as for any other.

A package without the field loads as before and keeps its digest, and its layouts give the same nets. Labels on its
pin and label layers go on naming nothing, and `nets` and `lvs` say which layers lack the field. Adding the field
changes the digest, so give the package a new version. **It can change results:** labels that were ignored now name
nets, which can show shorts, opens and pins without metal in a layout that passed before. A SiliconCraft from before
the field refuses a package that has it.

## Native rules and vias

Rules, vias and devices refer to layers by their native IDs from `layers.toml`.

```toml
# rules.toml
[[rules]]
id = "M1.width"
kind = "min_width"
layer = 11
width_nm = 30

[[rules]]
id = "M1.space"
kind = "min_spacing"
layer = 11
spacing_nm = 70

[[rules]]
id = "M1.area"
kind = "min_area"
layer = 11
area_nm2 = 20000

[[rules]]
id = "active.width"
kind = "min_width"
layer = 1
width_nm = 100

[[rules]]
id = "active.space"
kind = "min_spacing"
layer = 1
spacing_nm = 120

[[rules]]
id = "active.over_gate"
kind = "min_extension"
layer = 1
over = 2
extension_nm = 90

[[rules]]
id = "gate.width"
kind = "min_width"
layer = 2
width_nm = 100

[[rules]]
id = "gate.space"
kind = "min_spacing"
layer = 2
spacing_nm = 110

[[rules]]
id = "gate.active_space"
kind = "min_spacing"
layer = 2
other = 1
overlap = "allowed"
spacing_nm = 40

[[rules]]
id = "gate.end_cap"
kind = "min_extension"
layer = 2
over = 1
extension_nm = 65

[[rules]]
id = "contact.gate_space"
kind = "min_spacing"
layer = 10
other = 2
overlap = "allowed"
spacing_nm = 45

[[rules]]
id = "contact.active_space"
kind = "min_spacing"
layer = 10
other = 1
overlap = "allowed"
spacing_nm = 55

[[rules]]
id = "contact.in_active"
kind = "min_enclosure"
inner = 10
outer = 1
inner_beside_outer = "allowed"
enclosure_nm = 20

[[rules]]
id = "contact.in_gate"
kind = "min_enclosure"
inner = 10
outer = 2
inner_beside_outer = "allowed"
enclosure_nm = 25

[[rules]]
id = "contact.landing"
kind = "unsupported"
description = "Every contact lies on exactly one of active and gate"

[[rules]]
id = "contact.in_metal1"
kind = "min_enclosure"
inner = 10
outer = 11
enclosure_nm = 10

[[rules]]
id = "nplus.width"
kind = "min_width"
layer = 3
width_nm = 150

[[rules]]
id = "nplus.space"
kind = "min_spacing"
layer = 3
spacing_nm = 80

[[rules]]
id = "nplus.active_space"
kind = "min_spacing"
layer = 3
other = 1
overlap = "allowed"
spacing_nm = 60

[[rules]]
id = "nplus.of_active"
kind = "min_enclosure"
inner = 1
outer = 3
inner_beside_outer = "allowed"
enclosure_nm = 30

[[rules]]
id = "pplus.width"
kind = "min_width"
layer = 4
width_nm = 150

[[rules]]
id = "pplus.space"
kind = "min_spacing"
layer = 4
spacing_nm = 80

[[rules]]
id = "pplus.active_space"
kind = "min_spacing"
layer = 4
other = 1
overlap = "allowed"
spacing_nm = 60

[[rules]]
id = "pplus.of_active"
kind = "min_enclosure"
inner = 1
outer = 4
inner_beside_outer = "allowed"
enclosure_nm = 30

[[rules]]
id = "nplus.pplus_space"
kind = "min_spacing"
layer = 3
other = 4
spacing_nm = 0

[[rules]]
id = "nwell.width"
kind = "min_width"
layer = 5
width_nm = 300

[[rules]]
id = "nwell.of_active"
kind = "min_enclosure"
inner = 1
outer = 5
inner_beside_outer = "allowed"
enclosure_nm = 100

[[rules]]
id = "low_vt.width"
kind = "min_width"
layer = 6
width_nm = 100

[[rules]]
id = "low_vt.of_active"
kind = "min_enclosure"
inner = 1
outer = 6
inner_beside_outer = "allowed"
enclosure_nm = 40
```

```toml
# vias.toml
[[vias]]
name = "active_contact"
bottom = 1
cut = 10
top = 11
cut_size_nm = 50
cut_spacing_nm = 60

[[vias]]
name = "gate_contact"
bottom = 2
cut = 10
top = 11
cut_size_nm = 50
cut_spacing_nm = 60

[[vias]]
name = "via12"
bottom = 11
cut = 12
top = 13
cut_size_nm = 20
cut_spacing_nm = 10
```

| Rule kind | Fields after `id` and `kind` |
| --- | --- |
| `min_width` | `layer`, `width_nm` |
| `min_spacing` | `layer`, optional `other`, optional `overlap` if there is an `other`, `spacing_nm` |
| `min_enclosure` | `inner`, `outer`, optional `inner_beside_outer`, `enclosure_nm` |
| `min_extension` | `layer`, `over`, `extension_nm` |
| `min_area` | `layer`, `area_nm2` as a TOML integer or decimal string |
| `density` | `layer`, `min_percent`, `max_percent`, `window_nm` |
| `unsupported` | `description` |

Rule IDs and via names are unique within the package. A via connects two distinct conducting
layers through a third declared cut layer. Width, area, density window and via cut size are positive.
Spacing, enclosure and extension may be zero. `overlap` and `inner_beside_outer` are `"forbidden"` or `"allowed"`.
`overlap` is refused in a rule on a single layer, whatever its value, and so is a field that a kind doesn't have.
Density limits are ordered integers from 0 to 100.
Use `Technology::rules_for` for the rules associated with a layer, `via_between` for a bottom-to-top pair
and `via` for a via by its exact name.

### What each rule kind means

Native DRC and the generators read every rule as this section defines it. Declare a rule with one of these
kinds only if it means the same in the process. Otherwise declare it as `unsupported`. The report then names it
as not checked, which is better than a pass that means something else.

**Common to all kinds**

- A rule reads each layer merged through the placed hierarchy. Seams between shapes, cell boundaries, nets
  and labels play no part. A rule reads one layer ID: if the drawing, pin and fill shapes of a metal are
  separate layers, the space between them is not checked.
- A *shape* below is a piece of the merged layer that hangs together through edges. Pieces that only meet at a
  point are two shapes. Two layers *overlap*, or *meet*, if they share area. Touching is not overlapping.
- Distances are Euclidean, and a distance equal to the limit passes. Squares whose corners are 80 nm apart in
  both x and y are 113 nm apart, so they pass a limit of 100 nm. A process that compares the larger of the two
  extents would fail them.
- Within one layer, parallel edges count where they stand opposite each other. Corners count if they stand
  diagonally opposite and nothing else touches the box between them.
- Only shapes with edges along x and y can be checked. Any other shape on a layer of a checked rule stops the
  whole run with an error, and so does a layer above the size limits.
- Every violation repeats the ID of its rule, so a rule with an ID longer than 256 bytes is not checked. The
  report names it with that reason.

In the examples, `[x0, y0, x1, y1]` is a rectangle in nanometres.

**`min_width`**: how wide `layer` is, between parallel edges and also at a neck between two concave corners.
Pieces that only touch at a point are 0 nm wide there.

> `[0, 0, 10, 10]` with `[7, 6, 17, 16]` has a neck of 3 by 4 nm. It passes 5 nm and fails 6 nm.

**`min_spacing`** without `other`: the space between separate shapes of `layer`, and also in notches, slots and
holes of one shape. Shapes that touch at a point are 0 nm apart. With `other` equal to `layer`, the rule means the
same.

> `[0, 0, 10, 10]` and `[13, 14, 20, 20]` are 5 nm apart. They pass 5 nm and fail 6 nm.

#### Two layers that may overlap or lie apart

Some layers must never touch, such as the two implants. Others cross in every transistor, such as gate and active.
Two optional fields say which it is. Each takes `"forbidden"` or `"allowed"`, and a rule without the field forbids.

| Field | On | What it allows | Use it for | Never for |
| --- | --- | --- | --- | --- |
| `overlap` | `min_spacing` with `other` | The two layers may share area | Gate and active, a contact and the gate or active, an implant and the active of a tap | Layers that never cross, such as n-type and p-type implants |
| `inner_beside_outer` | `min_enclosure` | A shape of `inner` may share no area with `outer` | A contact in active and the same contact layer in gate, active in an implant or a well | A contact in metal, a via in either of its metals |

A field that stands in the wrong place gives a pass that nobody meant: a contact without metal, or two crossed
implants. A report therefore lists what each checked rule leaves out because of its field.

**`min_spacing`** with `other`, overlap forbidden: every point of one layer is at least the limit away from every
point of the other. Shared area is a violation at every limit, even 0. Shapes that touch are 0 nm apart, so they
pass 0 and fail 1 nm. Two implants that may abut but not overlap have a limit of 0. Distances within one of the
layers are not checked.

> `[0, 0, 10, 5]` on one layer and `[10, 0, 20, 5]` on the other pass 0 and fail 1 nm.

**`min_spacing`** with `other` and `overlap = "allowed"`: shared area is never a violation, however small it is. A
violation is a pair of sides or a pair of corners, one of each layer, that face each other from less than the
limit. **It doesn't matter what lies between them**, on either layer.

- Two parallel sides face each other if each has its own layer behind it, each looks towards the other, and they
  stand opposite each other over some length. Sides that coincide are 0 nm apart.
- An *outward corner* is a point where a layer covers one quadrant and neither quadrant beside it. The other layer
  plays no part in that. Two outward corners face each other if they point in opposite directions and each lies in
  the direction that the other points to. Straight above, straight beside and at the same point count.
- A report leaves out a pair with a nearer pair of the same sort between them.

Any two shapes, one of each layer, that share no area are therefore at least the limit apart at every point. If the
two layers don't overlap anywhere, both meanings of the rule give the same result. A limit of 0 can't be broken.

A gate that crosses active is no violation at any limit. Where the two outlines meet, the sides are perpendicular, so
they don't face each other. Around the crossing, everything counts. In this table, active is `[0, 0, 100, 60]` and
the gate is `[40, -20, 50, 75]`, unless the first column gives other shapes. The gate passes a limit as large as the
distance and fails the next one.

| Layout | Distance |
| --- | --- |
| The gate alone | none |
| Bend `[50, 65, 90, 75]` above active | 5 nm |
| Bend `[50, 60, 90, 70]`, flush with the edge of active | 0 nm |
| Bend `[50, 50, 90, 70]`, across that edge | none |
| L-shaped gate `[40, -20, 50, 30]`, `[40, 20, 120, 30]` that bends on active and leaves it on the right | none |
| Gate `[90, -20, 100, 80]`, `[90, 70, 130, 80]`, `[120, 30, 130, 80]` that comes back beside active | 20 nm |
| U-shaped gate `[20, -20, 30, 75]`, `[60, -20, 70, 75]`, `[20, 75, 70, 85]` with its base above active | 15 nm |
| Active with a step `[0, 60, 30, 100]` beside the gate | 10 nm |
| Gate `[40, -20, 60, 75]` without `[50, 60, 60, 65]`, a notch right above active | 5 nm |
| Gate `[-30, -40, -3, -4]`, corner to corner 3 by 4 nm from active | 5 nm |
| Gate `[103, 64, 120, 90]`, the same distance. A second gate `[95, -20, 101, 62]` over that corner of active changes nothing | 5 nm |
| Gate `[100, 0, 120, 60]` or `[100, 60, 110, 80]`, which touches active along an edge or at a point | 0 nm |
| Active `[0, 0, 10, 40]` and gate `[0, 30, 10, 60]`, `[0, 50, 50, 60]`, `[40, 40, 50, 50]`, whose end is level with active's corner | 30 nm |

A shape that lies wholly inside one of the other layer has no distance to it. It does have one to the next shape, and
also to another arm of the same shape or to the far side of a hole. Nets play no part, so such a violation can be
harmless.

> Contact `[5, 5, 55, 55]` in gate `[0, 0, 60, 60]` passes every limit. With a second gate `[70, 0, 130, 60]`, or if
> that is an arm of the same gate, it passes 15 nm and fails 16 nm. Contact `[5, 20, 15, 30]` in the gate without
> `[20, 20, 40, 40]` is 25 nm from the far side of the hole.

Three things are not a matter of distance here, so declare the rules that see them:

- A contact that lies half on a gate, such as `[50, 5, 100, 55]` on `[0, 0, 60, 60]`. `min_enclosure` fails it at
  every limit, with either meaning. Declare one for every such pair.
- A gate that ends on active, or turns back on it like a U. `min_extension` of gate over active reports it.
- A gate that runs along active and covers its edge by 1 nm. `min_extension` of active over gate reports it, because
  active ends on the gate. Gate and active need all three rules.

**`min_enclosure`**, every shape of `inner` on `outer`: every point of `inner` is at least the limit away from area
without `outer`, on all sides and diagonally. Area of `inner` without `outer` on it is a violation at every limit,
even 0. So is every shape of `inner` if the layout has no `outer` at all.

> `inner` `[5, 5, 10, 10]` in `outer` `[0, 0, 15, 20]` passes 5 nm. It fails 6 nm on three sides.

**`min_enclosure`** with `inner_beside_outer = "allowed"`: a shape of `inner` that shares no area with `outer` is not
judged. Every other shape is judged as a whole, exactly as above. With `outer` `[0, 0, 15, 20]`:

| `inner` | Result |
| --- | --- |
| `[5, 5, 10, 10]` | passes 5 nm and fails 6 nm |
| `[30, 5, 35, 10]`, apart from `outer` | not judged |
| `[15, 5, 20, 10]`, which touches it from outside | not judged. The `min_spacing` of the pair sees 0 nm |
| A shape in a hole of `outer` | not judged |
| `[13, 5, 18, 10]`, partly on it | fails every limit |
| `[12, 5, 20, 10]`, if `outer` has a second shape `[17, 0, 30, 20]` | fails every limit, because the 2 nm between the two are not covered |
| The same, if the second shape is `[15, 0, 30, 20]` | passes 5 nm, because `outer` is one shape there |

A contact on neither active nor gate passes both of its enclosure rules with this field, and a contact on the channel
can pass them too. No kind of rule says that every contact lies on exactly one of the two. Declare it as
`unsupported`, as this page's `contact.landing` does, so that every report names it.

#### Extension, area and density

**`min_extension`**: how far `layer` goes on past `over` where it crosses it. Of gate over active, this is the end
cap. Of active over gate, it is the length of the source and drain. It has two parts:

- From each side of `over` that `layer` covers, `layer` goes on straight outwards for at least the limit. Another
  `over` shape on the way changes nothing. From a corner of `over` that `layer` covers all around, the distance
  to the nearest notch in `layer` counts in the same way.
- `layer` crosses `over` completely. It is a violation at every limit, even 0, if `layer` ends on `over`, has a stub
  on it, turns back on it like a U or a ring, or covers just one of its corners. Other bends and steps on `over`
  pass if every arm leaves `over`. So does a `layer` shape that covers one end of `over` or all of it.

The exact test for the second part counts the corners of `layer` that have `over` across both of their edges. A shared
area is a violation if one of its edges has outward corners at both ends and `over` across all of it, or if one of its
outlines, outer or around a hole, has more outward than inward corners. So a covered corner of `over` passes if a slot
in `layer` splits the cover into two arms. An end of `layer` at the edge of a slot in `over` is not such a violation
either, but it extends into the slot by 0 nm.

Nothing is checked where the two layers share no area. A gate that stops just before active is not reported.

> `over` `[0, 0, 100, 60]` and `layer` `[40, -20, 50, 75]`: passes 15 nm and fails 16 nm at the top.
> `over` `[0, 0, 20, 12]` and `layer` `[8, -4, 10, 6]`: always fails, because `layer` ends on `over`.

This is not an enclosure. A contact that sticks out of one straight side of a metal passes `min_extension` of the
metal over the contact.

**`min_area`**: the area of each separate shape of `layer`. Pieces that share an edge are one shape, pieces that
touch at a point are two, and holes don't count.

**`density`**: not checked by a run yet. The rule declares a window, but neither the step between windows nor the
area they must cover, so a report names it as not checked.

#### What to declare as `unsupported`

- A rule that measures corners by their larger extent, or only counts edges that face each other.
- A limit that depends on the width, the parallel length or the net of a shape, or that is different for notches.
- A different limit for a gate's own active and for unrelated active, or an exemption for shapes of one net.
- An enclosure on two sides only, or one that reads a combination of layers.
- An enclosure that `inner` may keep in part, such as a tap that lies half in one implant and half in the other. A
  shape that is partly on `outer` always fails.
- A rule that forbids bends of `layer` on `over`, or allows it to turn back there, such as a U-shaped gate. A bend
  of a crossing gate that covers the edge of active by 1 nm can pass all three rules for gate and active.
- A rule that holds only in some places, such as a wider spacing in large contact arrays.

If two rules limit the same thing, both hold. Native DRC doesn't check the manufacturing grid or the sizes in
`vias.toml`.

#### Packages from before the two fields

A package without the fields loads as before and keeps its digest. DRC gives it the same results as before: a rule on
two layers that says nothing reports every overlap and every shape beside the outer layer. So no old failure turns
into a pass. The generators used to accept such rules for gate and active and for contacts. They now refuse them, and
name each rule and the field that it lacks.

## Devices

```toml
# devices.toml
[[devices]]
name = "nmos_core"
kind = "nmos"
spice_model = "nmos_core_model"
spice_definition = "model"
terminals = ["d", "g", "s", "b"]
parameters = ["w", "l", "m"]

[devices.layout]
active = 1
gate = 2
implant = 3
source_drain_via = "active_contact"
gate_via = "gate_contact"
min_width_nm = 200
max_width_nm = 10000
min_length_nm = 100

[devices.layout.bulk_tap]
active = 1
implant = 4
via = "active_contact"

[[devices]]
name = "pmos_low_vt"
kind = "pmos"
spice_model = "pmos_low_vt"
spice_definition = "subcircuit"
terminals = ["d", "g", "s", "b"]
parameters = ["w", "l"]

[devices.layout]
active = 1
gate = 2
implant = 4
well = 5
markers = [6]
source_drain_via = "active_contact"
gate_via = "gate_contact"
min_width_nm = 300
min_length_nm = 150

[devices.layout.bulk_tap]
active = 1
implant = 3
via = "active_contact"

[[devices]]
name = "pmos_core"
kind = "pmos"
spice_model = "pmos_core_model"
spice_definition = "model"
terminals = ["d", "g", "s", "b"]
parameters = ["w", "l", "ad", "as", "m"]
optional_parameters = ["ad", "as"]

[devices.layout]
active = 1
gate = 2
implant = 4
well = 5
source_drain_via = "active_contact"
gate_via = "gate_contact"
min_width_nm = 200
max_width_nm = 10000
min_length_nm = 100

[devices.layout.bulk_tap]
active = 1
implant = 3
via = "active_contact"

[[devices]]
name = "gate_resistor"
kind = "resistor"
spice_model = "gate_resistor_model"
spice_definition = "model"
terminals = ["1", "2"]
parameters = ["w", "l"]
```

| Field | Meaning |
| --- | --- |
| `name` | Name that schematics and generators use |
| `kind` | `nmos`, `pmos`, `npn`, `pnp`, `resistor`, `capacitor`, `diode` or `inductor` |
| `spice_model` | Name that a netlist line uses |
| `spice_definition` | `model` if the library defines that name with `.model`, or `subcircuit` if it uses `.subckt` |
| `terminals` | Terminal names in SPICE netlist order |
| `parameters` | Parameter names that the model accepts, or `[]` |
| `optional_parameters` | Optional. Those of `parameters` that an instance may leave out |
| `finger_count` | Optional, for MOS devices only. The one of `parameters` that counts gate fingers |
| `layout` | Optional layer roles and size limits, for MOS devices only |

The position of a terminal gives its role:

| Kind | Terminals |
| --- | --- |
| `nmos`, `pmos` | drain, gate, source, bulk |
| `npn`, `pnp` | collector, base, emitter and an optional substrate |
| `diode` | anode, cathode |
| `resistor`, `capacitor`, `inductor` | two terminals |

Terminals may have any name, but a usual name such as `d`, `gate` or `cathode` in the wrong position is
refused.

Device, model and parameter names use ASCII letters, digits and underscores, and don't start with a digit.
Terminal names follow the same rule but may start with a digit. SPICE ignores letter case, so two devices
whose names differ only in case are refused, and so are two such terminals or parameters of one device.
Devices of one kind may share a model if they spell it the same way. `Technology::device` still needs the exact name.

A device in a schematic must set every parameter that `optional_parameters` doesn't list. If the list is
missing, that is all of them. The exception is `m`, the number of devices in parallel: it may always be left
out, and then the device counts once. List a parameter as optional only if its default in the model is what a
designer expects, because a netlist then uses that default without a message. Each entry is spelled as in
`parameters` and occurs once. The loader doesn't check the defaults against the model.

Models differ in what `w` means for a transistor with several gate fingers. If it is the width of all fingers together,
name the parameter that counts them in `finger_count`: with `finger_count = "ng"`, `w=2u ng=2` is two fingers of
1 um each. A comparison with a layout then goes finger by finger, unless it adds up widths, and the size limits below
hold for one finger. The parameter is spelled as in `parameters`, which also has `w`. Devices that share a model have
the same `finger_count`.
Without the field, a schematic that sets such a parameter does not match a layout, because nothing says what it means.

Parameter values are written to a netlist as the designer gave them, and this format has no unit for them.
SPICE takes `w=1u` as one micrometre and `w=1` as one metre. Which unit a parameter has is a property of the
model, so check its documentation.

### MOS layout

A device without a `[devices.layout]` table can be netlisted, but `DeviceDef::mos_layout` refuses it, so it
can't be generated. A layout on any other kind of device is refused, because this format doesn't define
the layer roles of those devices yet.

| Field | Meaning |
| --- | --- |
| `active` | Diffusion. The part under the gate is the channel and the rest is source and drain. |
| `gate` | Gate conductor |
| `implant` | Optional. Implant drawn over the source and drain. |
| `well` | Well drawn around the device: n-type for `pmos`, p-type for `nmos`. Required for `pmos`. Without it, the device sits in the substrate. |
| `markers` | Optional. Other layers that cover the whole device and tell it apart from similar devices. |
| `source_drain_via` | Name of the via from `active` upwards |
| `gate_via` | Name of the via from `gate` upwards |
| `bulk_tap` | Optional table with `active`, optional `implant` and `via`: the contact to the well or substrate. `abutted_min_nm` is optional, see below. |
| `min_width_nm`, `max_width_nm` | Drawn channel width of one gate finger. The maximum is optional. |
| `min_length_nm`, `max_length_nm` | Drawn channel length. The maximum is optional. |

The substrate is p-type. Each layer has one role, except that the tap may use the same active layer as the
device. In that case at least one of the two implants must be declared. `active`, `gate` and the tap's
`active` have the purpose `drawing`. The other roles may also use `marker` layers. Limits are positive
multiples of the manufacturing grid.

The cut and top layers of the contact vias have the purpose `drawing` and no role in the device. A contact
that ends on `gate` or `active` would short two terminals, so it is refused.

An implant, well or marker layer has one meaning in the whole package: an implant or a well, n-type or
p-type, or a marker. The source and drain implant of `nmos` and the tap implant of `pmos` are n-type, and the
other two implants are p-type. A layer that two devices use differently is refused.

Two devices of one kind may have the same layers. Such devices look the same in a layout, so give each its
own `markers` if they must be told apart there.

A layout can tie a source to its well or substrate by letting the source diffusion go on under the implant of the tap.
Silicide on the surface connects the two. If the process allows this, `abutted_min_nm` is the side of the smallest square
that the part under the tap's implant has to hold. LVS then divides such diffusion at the edges of the implants. A
source or drain that goes on across the edge of a well is still reported. Without
the field, LVS reports a transistor with such a source as not understood. The tap needs the `active` layer of the device
for this. The size is a positive multiple of the grid, and is the same for all taps with the same `active`, `implant`
and `well`.

### Rules that the generators need

The rules mean the same here as in [What each rule kind means](#what-each-rule-kind-means). A generator refuses a
device if one of the rules below is missing or forbids what the cell has to do. It names all of them before it draws
anything. Declare 0 for a spacing, an enclosure or an extension only if the process has no such limit. The width of a
layer without a limit is the manufacturing grid. The page's own `rules.toml` has everything its transistors and their
guard rings need.

| Rule | A transistor needs it for |
| --- | --- |
| `min_width` | `active`, `gate`, contact metal, `implant`, `well` and every marker |
| `min_spacing` | `active`, `gate` and contact metal, each to itself. `gate` to `active`, the source and drain cut to `gate`, and the gate cut to `active` |
| `min_enclosure` | The source and drain cut in `active` and in metal, the gate cut in `gate` and in metal, and `active` in `implant`, `well` and every marker |
| `min_extension` | `gate` over `active` |

With a bulk contact it also needs `min_width` of the tap's `active` and `implant`, `min_spacing` of the tap's
`active` to `active`, `gate` and `implant` and of the tap's `implant` to `active` and `implant`, and
`min_enclosure` of the tap's cut in its `active` and in metal and of the tap's `active` in its `implant`, `well`
and every marker.

A guard ring needs `min_width` of the tap's `active` and `implant`, contact metal and `well`. It needs
`min_spacing` of the tap's `active`, the tap's `implant` and contact metal, each to itself, of the tap's `active`
to `active`, `gate` and `implant`, and of the tap's `implant` to `active` and `implant`. It needs
`min_enclosure` of the tap's cut in its `active` and in metal, and of the tap's `active` in its `implant` and
`well`.

An array of vias needs `min_width` of both layers and `min_enclosure` of the cut in both.

Some of these rules have to allow what the cell does. A silent rule is refused there. Every other rule named above may
have either meaning.

| Field | Rule | Needed if |
| --- | --- | --- |
| `overlap = "allowed"` | `gate` to `active` | always in a transistor |
| | A cut layer to `gate` or `active` | a contact of the transistor on that cut layer starts on that layer. With one contact layer for both, this is the source and drain cut to `gate` and the gate cut to `active` |
| | `implant` to the tap's `active`, `gate` to the tap's `active` | the transistor has a bulk contact on its own `active` layer |
| | The tap's `implant` to `active` | the same, and in a guard ring if the tap is on the `active` layer of the device |
| `inner_beside_outer = "allowed"` | A cut layer in `gate` or in an `active` | another contact of the transistor on that cut layer starts on another layer |
| | `active` in `implant`, the tap's `active` in its `implant` | the transistor has a bulk contact on its own `active` layer |

The generators draw with bounding boxes and keep the larger of the gaps along x and y at the limit. The real distance
is never less than that, so this only makes a cell a little larger. A `min_extension` of the outer layer over the inner
one counts as an enclosure when a cell is drawn. Then native DRC checks the finished cell against every declared rule.
A cell that a generator returns therefore passes DRC on its own, except for `density` and `unsupported` rules, which it
lists as unchecked.

This last check also sees rules that the generator didn't ask about, such as a silent `min_spacing` of `implant` to
`gate`. The refusal names every rule that the cell breaks, says what is wrong, and gives the field if a permission alone
would let the cell pass that rule. One case is easy to miss:
without `inner_beside_outer = "allowed"`, a `min_enclosure` fails if a cell draws the inner layer and not the outer one.
An array of the active contact has no implant or well, an `nmos` in the substrate has no n-well, and a guard ring has
none of the device's markers. This is why `nwell.of_active` and `low_vt.of_active` have the field.

The spacing between conductors or cuts and the extension of the gate can't be 0, because parts of the device would
touch. The spacing between implants can be 0. `cut_spacing_nm` applies beside any `min_spacing` of the cut layer. The
generators need a `cut_size_nm` that is a multiple of the manufacturing grid and layers with the purpose `drawing` for
every via they draw.

Declare every other rule that the process has, because a generator can't tell that one is missing. Without a
`min_extension` of `active` over `gate`, for example, the source and drain are only as long as their contacts,
the gate spacing and the metal need. Without a `min_spacing` of the tap's `implant` to `gate`, that implant may
touch the end of the gate, although it never overlaps it. A marker always covers the whole gate, but without a
`min_enclosure` of `gate` in the marker their edges may coincide.

## Process corners

```toml
# corners.toml
[[corners]]
name = "typical"
model_library = "models/core.lib"
section = "tt"

[[corners]]
name = "slow"
model_library = "models/core.lib"
section = "ss"
```

```spice
* models/core.lib
.lib tt
.model nmos_core_model nmos (level=1 vto=0.5 kp=100u)
.model pmos_core_model pmos (level=1 vto=-0.5 kp=40u)
.model gate_resistor_model r (rsh=10)
.subckt pmos_low_vt d g s b w=1u l=1u
M1 d g s b pmos_low_vt_core w={w} l={l}
.model pmos_low_vt_core pmos (level=1 vto=-0.3 kp=40u)
.ends
.endl

.lib ss
.model nmos_core_model nmos (level=1 vto=0.6 kp=80u)
.model pmos_core_model pmos (level=1 vto=-0.6 kp=30u)
.model gate_resistor_model r (rsh=12)
.subckt pmos_low_vt d g s b w=1u l=1u
M1 d g s b pmos_low_vt_core w={w} l={l}
.model pmos_low_vt_core pmos (level=1 vto=-0.4 kp=30u)
.ends
.endl
```

A corner selects one section of one model library. Corner names are unique when letter case is ignored.
`model_library` is the exact path of a package file, relative to the package directory and separated by
`/`. Absolute paths, `.` and `..`, colons, backslashes, double quotes, control characters and components that
end in a dot or start or end with a space are refused. A section name uses ASCII letters, digits and
underscores.

The loader doesn't read the model library. It doesn't check that the section or a device's model
exists, or follow the library's own includes. `simulate` reads the library when it runs a corner. It then refuses a
library that includes further files, holds a control block or loads code, and ngspice reports a missing model.

## Capacitance of wires

```toml
# parasitics.toml
source = "Made-up round values for a made-up process"

[[wire_capacitances]]
layer = 2
area_af_per_um2 = 100
edge_af_per_um = 50

[[wire_capacitances]]
layer = 11
area_af_per_um2 = 40
edge_af_per_um = 40

[[wire_capacitances]]
layer = 13
area_af_per_um2 = 20
edge_af_per_um = 30
```

`pex` and `simulate --parasitics` calculate the capacitance of the wires of a layout from this file. A package without it
loads as before and keeps its digest, and both commands then refuse it. A SiliconCraft from before the file refuses a
package that names it.

The two values of a layer describe a wire with nothing else near it: how much capacitance it has to the substrate for each
square micrometre of its area, and for each micrometre of its outline. One aF is a thousandth of a fF.

| Field | Meaning |
| --- | --- |
| `source` | One line of up to 500 bytes: the document, the process condition, such as typical or maximum, and the temperature that the values hold for. Every report and every SPEF file shows it. |
| `layer` | Native ID of a conducting layer with the purpose `drawing`, such as a metal or the gate |
| `area_af_per_um2` | Capacitance to the substrate for each um2 of area, in aF |
| `edge_af_per_um` | Capacitance to the substrate for each um of outline, in aF, along all sides, ends and holes |

> A metal1 line `[0, 0, 1000, 100]` has 0.1 um2 and 2.2 um of outline: 0.1 × 40 aF + 2.2 × 40 aF = 92 aF, or 0.092 fF.

A value is a TOML integer, or a string for decimal places, such as `"62.3"`. It is above 0, at most 1,000,000 and has at
most 6 decimal places. **Both values are required, and neither can be 0.** Without its outline, the line above would have
4 of its 92 aF, and nothing about that number would look wrong.

**Where to find them.** Process documents list them as area and fringe or perimeter capacitance to the substrate, often as a
typical and a maximum. Take both from the same condition. In a LEF file they are `CAPACITANCE CPERSQDIST`, in pF per um2, and
`EDGECAPACITANCE`, in pF per um. Multiply each by 1,000,000: `6.23E-05` becomes `"62.3"`. LEF adds them up for a wire in the
same way. Some files have 0 for the edge, or leave out a layer. Then leave the layer out here too.

**One set of values serves every corner and temperature.** The simulation of a slow corner uses them too. `source` is what
tells a reader which condition they are from.

A layer without an entry is no error. `pex` lists the wires that a layout has on it and gives no value to their nets. A
package is refused if

- an entry names an unknown layer, a layer that another entry has, or one that doesn't conduct.
- an entry names the cut layer of a via, or a layer with another purpose than `drawing`. A pin shape over metal would
  count twice.
- an entry names the `active` of a device or of a bulk tap. Models describe the capacitance of junctions, from `ad`, `as`,
  `pd` and `ps`.
- one of the two values is missing, or is a TOML float, `"1e3"`, `"-1"` or `0`.
- `source` is missing, is empty, or has a double quote or a control character, which a SPEF file can't hold.

The wires are taken as if each were alone above the substrate. Capacitance between wires, the resistance of wires, and
contacts and vias have no place in this format yet.
[ADR 0009](adr/0009-parasitic-extraction.md) says what is calculated and why.

## Package identity

The lock records the name, version and SHA-256 digest. The digest includes every regular file in
ascending UTF-8 relative path order, using `/` between path components. Each file contributes an
eight-byte big-endian path length, the path bytes, an eight-byte big-endian content length and the
file bytes. The stream begins with `SiliconCraft PDK package v1` followed by a zero byte.

`siliconcraft_pdk::verify` compares a lock to an installed directory. Package files and directory
entries must use UTF-8 names, and files inside a package must be regular files. Moving an unchanged
package preserves its digest.
The loader checks the file list and metadata again after reading a package and refuses observed
changes during the read.

The digest is of the exact bytes. Git on Windows often changes the line ends of text files at checkout, and the package
is then refused as another one. If you keep packages in Git, put a file `.gitattributes` with the line `* -text` in the
folder above them, and not in a package.

## Binding a project to a package

`siliconcraft-cli new --pdk` makes a project with the lock of a package. `add-package` gives the lock to a project
that has none, and `Session::add_package` does the same in Rust. A project keeps its package: no command removes the
lock or replaces it, also not with that of another version.

`add-package` first compares the design with the package. It refuses the package if

- a shape or a label in any view of any cell is on a layer that the package doesn't have. The numbers that schematics
  and symbols use for the parts of a drawing are not layers.
- a cell with a schematic or a symbol has the name of a device, or of a subcircuit that a device uses, in any case. One
  exception: a cell with exactly the name of a device, a symbol whose pins have the names of its terminals and no
  schematic stands for this device from then on.
- the library that has the name of the package can't hold the cells of the devices: one of these names is taken by a
  cell that can't stand for the device, or the library is read-only and has no cell for a device.

The same holds for the saved design if there are unsaved edits, and for the designs that undo and redo can bring back.

Some things are only reported, for a person to look at: the layers that the design uses, with the names, purposes and
GDSII numbers that the package gives them; layouts with shapes off the grid, which `snap` can move; and cells that now
stand for a device. The positions of placed cells and the shapes of abstracts are not compared with the grid. A layer
that has the same number in the package but was drawn with another meaning can't be detected. An instance in a
schematic that doesn't fit the devices is refused when the schematic is netlisted, as in any project.
