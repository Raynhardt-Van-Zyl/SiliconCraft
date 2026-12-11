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
The current GDSII codec supports layer and datatype numbers from 0 through 63.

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
