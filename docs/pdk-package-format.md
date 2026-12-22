# Installed PDK package format

An installed package directory holds `pdk.toml`, `layers.toml` and any accompanying package files.
`siliconcraft_pdk::load` reads one directory. `list_installed` discovers packages stored as
`<root>/<name>/<version>`, using the exact name and version declared in `pdk.toml`.

## Package metadata

```toml
schema = 1
name = "example"
version = "1.0.0"
process = "Example process"
grid_nm = 5
```

Name and version are directory names. The manufacturing grid is a positive integer in nanometres.
The loader marks this schema experimental.

## Physical layers

```toml
[[layers]]
id = 11
name = "metal1"
gds_layer = 5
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

Set `rules_file = "rules.toml"` and `vias_file = "vias.toml"` in `pdk.toml` to load the
corresponding declarations. Both settings are optional. Use the native layer IDs from `layers.toml`.

```toml
[[rules]]
id = "M1.width"
kind = "min_width"
layer = 11
width_nm = 30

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
Use `Technology::rules_for` for the rules associated with a layer and `via_between` for a bottom-to-top pair.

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
