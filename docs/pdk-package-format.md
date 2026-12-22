# Installed PDK package format

An installed package directory holds `pdk.toml`, `layers.toml` and any accompanying package files.
`siliconcraft_pdk::load` reads one directory. `list_installed` discovers packages stored as
`<root>/<name>/<version>`, using the exact name and version declared in `pdk.toml`.

The examples on this page form one complete package. Each block starts with its file name. The process
and all its numbers are made up. A test loads the package from this page.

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
```

Name and version are directory names. The manufacturing grid is a positive integer in nanometres.
The loader marks this schema experimental.

The four `_file` settings are optional and accept only the names shown. A package file that `pdk.toml`
doesn't name is hashed but not interpreted. `devices.toml` and `corners.toml` may each have up to 1 MiB
(1,048,576 bytes), because parsing takes far more memory than the text.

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
```

Each `[[layers]]` entry has a unique native ID, exact name and GDS layer and datatype pair. Purpose
is one of `drawing`, `pin`, `label`, `blockage`, `fill` or `marker`. Layer lookups use the exact name
or GDS pair. The list retains the authored order.
GDS layer and datatype numbers are 0 to 65535, the 16 bits that a GDSII record holds. For labels, the
datatype is the text type. An export that keeps to the limits of the Release 6 manual
(`--gds-limits release-6`) accepts only 0 to 63.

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
spacing_nm = 45

[[rules]]
id = "contact.active_space"
kind = "min_spacing"
layer = 10
other = 1
spacing_nm = 55

[[rules]]
id = "contact.in_active"
kind = "min_enclosure"
inner = 10
outer = 1
enclosure_nm = 20

[[rules]]
id = "contact.in_gate"
kind = "min_enclosure"
inner = 10
outer = 2
enclosure_nm = 25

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
spacing_nm = 60

[[rules]]
id = "nplus.of_active"
kind = "min_enclosure"
inner = 1
outer = 3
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
spacing_nm = 60

[[rules]]
id = "pplus.of_active"
kind = "min_enclosure"
inner = 1
outer = 4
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
| `min_spacing` | `layer`, optional `other`, `spacing_nm` |
| `min_enclosure` | `inner`, `outer`, `enclosure_nm` |
| `min_extension` | `layer`, `over`, `extension_nm` |
| `min_area` | `layer`, `area_nm2` as a TOML integer or decimal string |
| `density` | `layer`, `min_percent`, `max_percent`, `window_nm` |
| `unsupported` | `description` |

Rule IDs and via names are unique within the package. A via connects two distinct conducting
layers through a third declared cut layer. Width, area, density window and via cut size are positive.
Spacing, enclosure and extension may be zero. Density limits are ordered integers from 0 to 100.
Use `Technology::rules_for` for the rules associated with a layer, `via_between` for a bottom-to-top pair
and `via` for a via by its exact name.

### What the rules mean

Shapes of one layer are merged first. The merged layer is cut into its widest horizontal bands, called
pieces below. An island is a set of pieces connected by shared edges. Two pieces that touch at a point
aren't connected. The gap between two pieces is the larger of their gaps along x and along y, so it is never
more than the real distance.

| Rule kind | Met when |
| --- | --- |
| `min_width` | Both sides of every piece are at least `width_nm`, and so is every edge that two pieces share. |
| `min_spacing` on one layer | Any two pieces that share no edge have a gap of at least `spacing_nm`. This includes notches. `other` may be left out or repeat `layer`. |
| `min_spacing` between two layers | Any two pieces that don't overlap, one of each layer, have a gap of at least `spacing_nm`. The pieces of two islands are exempt only if one island lies wholly inside the other, such as a contact in its own pad. |
| `min_enclosure` | Every island of `inner` that overlaps `outer` is covered by it, with `enclosure_nm` to spare on every side and at every corner. An island beside `outer` is exempt, because one cut layer can serve several contacts. |
| `min_extension` | Where `layer` overlaps a piece of `over`, it passes two opposite sides of it, and passes every side it reaches by `extension_nm`. Of the gate over active, this is the end cap. Of active over the gate, it is the length of the source and drain. Of an implant over active, it is an enclosure. |
| `min_area` | Every island has at least `area_nm2`. Holes don't count. |

If two rules limit the same thing, both hold. The generators in `siliconcraft-pcell` measure every cell this
way. A band can be shorter than the shape it is part of, such as the side of a small ring, and then the
measurement may refuse a legal cell. Shapes of two layers that overlap aren't too close by these rules, so a
wire may cross a gate. `density` and `unsupported` rules are only reported as unchecked. Enter a rule that
holds only in some places, such as a wider spacing in large contact arrays, as `unsupported`.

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
| `bulk_tap` | Optional table with `active`, optional `implant` and `via`: the contact to the well or substrate |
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

### Rules that the generators need

A generator refuses a device if one of these rules is missing, and names all that are. Declare 0 for a
spacing, an enclosure or an extension only if the process has no such limit. The width of a layer without a
limit is the manufacturing grid. The page's own `rules.toml` has everything its transistors and their guard rings
need.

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

A `min_extension` of the outer layer over the inner one counts as an enclosure. The spacing between conductors
or cuts and the extension of the gate can't be 0, because parts of the device would touch. The spacing between
implants can. `cut_spacing_nm` applies beside any `min_spacing` of the cut layer. The generators need a
`cut_size_nm` that is a multiple of the manufacturing grid and layers with the purpose `drawing` for every via
they draw.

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
exists, or follow the library's own includes.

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
