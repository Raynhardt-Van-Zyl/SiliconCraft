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
.model gate_resistor_model r (rsh=10)
.subckt pmos_low_vt d g s b w=1u l=1u
M1 d g s b pmos_low_vt_core w={w} l={l}
.model pmos_low_vt_core pmos (level=1 vto=-0.3 kp=40u)
.ends
.endl

.lib ss
.model nmos_core_model nmos (level=1 vto=0.6 kp=80u)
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
