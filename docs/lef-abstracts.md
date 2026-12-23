# LEF cell abstracts

SiliconCraft reads the `MACRO` statements of LEF 5.3 to 5.8 files as abstract views of cells, and writes them as
LEF 5.8. An abstract is what a placer or router needs of a cell: its area, its pins and the areas it blocks.
[ADR 0005](adr/0005-abstract-views.md) says how it is stored and which coordinates it has.

```lef
VERSION 5.8 ;
MACRO INV
  CLASS CORE ;
  FOREIGN INV 0 0 ;
  SIZE 0.96 BY 2.72 ;
  PIN A
    DIRECTION INPUT ;
    PORT
      LAYER met1 ;
      RECT 0.1 1 0.3 1.4 ;
    END
  END A
  OBS
    LAYER met1 ;
    RECT 0.5 0.4 0.7 2.3 ;
  END
END INV
END LIBRARY
```

## What an import does

- Each `MACRO` goes to the cell with exactly its name in the chosen library. If there is none, a cell is made. A
  cell that has an abstract already is not changed, and the import is refused.
- Import layouts first. GDSII import refuses a cell name that exists, and LEF import does not.
- If the cell has a layout, the file has to say that the two share coordinates: with `FOREIGN`, the name of the
  cell and a point, which may be left out if `ORIGIN` is 0 0. Without `FOREIGN` the abstract is only accepted if its
  area starts at 0 0, with a warning.
- The import warns about pins with no layout shape under them on the same layer. It compares bounds only, so it
  finds a file of other cells or with other coordinates. It does not prove that the abstract fits the layout. A
  cell whose layout places other cells, or that takes too long to compare, is only counted.
- All of the file is imported or nothing is.

Lengths are decimal micrometres of any length and form, such as `0.19`, `.5` or `1.5E-1`. One that is not a whole
number of nanometres is refused and never rounded. `UNITS` does not change lengths.

## Statements

**Kept** is in the design and in an export. **Counted** is left out, and the report has the kind, how often it
occurs and where the first one is. Everything that is in neither list is **refused**, with its line, because
skipping an unknown statement could change what the rest means.

| Where | Kept | Counted |
| --- | --- | --- |
| File | `VERSION`, `BUSBITCHARS "[]"`, `DIVIDERCHAR "/"`, `NAMESCASESENSITIVE ON`, `MACRO`, `END LIBRARY` | other `BUSBITCHARS` and `DIVIDERCHAR`, `NAMESCASESENSITIVE OFF`, `BEGINEXT` |
| Technology | | `UNITS`, `PROPERTYDEFINITIONS`, `LAYER`, `VIA`, `VIARULE`, `NONDEFAULTRULE`, `SPACING`, `SITE`, `MANUFACTURINGGRID`, `USEMINSPACING`, `CLEARANCEMEASURE`, `MAXVIASTACK`, `NOWIREEXTENSIONATPIN`, `FIXEDMASK` |
| `MACRO` | `CLASS`, `FOREIGN`, `ORIGIN`, `SIZE`, `SYMMETRY`, `SITE`, `PIN`, `OBS` | `EEQ`, `LEQ`, `SOURCE`, `FIXEDMASK`, `DENSITY`, `PROPERTY`, a `FOREIGN` without a point beside an `ORIGIN` that is not 0 0 |
| `PIN` | `DIRECTION`, `USE`, `SHAPE`, `PORT` | `TAPERRULE`, `NETEXPR`, `SUPPLYSENSITIVITY`, `GROUNDSENSITIVITY`, `MUSTJOIN`, `PROPERTY`, `ANTENNAMODEL`, `ANTENNASIZE`, `ANTENNAMETALAREA`, `ANTENNAMETALLENGTH`, `ANTENNAPARTIALMETALAREA`, `ANTENNAPARTIALMETALSIDEAREA`, `ANTENNAPARTIALCUTAREA`, `ANTENNADIFFAREA`, `ANTENNAGATEAREA`, `ANTENNAMAXAREACAR`, `ANTENNAMAXSIDEAREACAR`, `ANTENNAMAXCUTCAR` |
| `PORT`, `OBS` | `LAYER`, `WIDTH`, and `RECT`, `PATH` and `POLYGON` with or without `ITERATE` | `CLASS` in a `PORT`, a `PORT` without geometry, geometry on a layer that you leave out |

Pins that belong together through `MUSTJOIN` become separate nets. A `PROPERTY` whose name starts with `LEF57_` or
`LEF58_` is counted under its own name, because it can change what the block means.

### Kept in another form

Each of these gives a warning, except where it says so.

- A `POLYGON` always runs counter-clockwise, without a warning. Repeated points and spikes without area are
  dropped. An axis-parallel polygon that touches itself becomes the rectangles that it covers.
- Each copy of an `ITERATE` statement becomes a shape. `STEP` is the distance from one copy to the next.
- A missing `DIRECTION` is read as `INPUT`. A missing `USE` is `SIGNAL`, without a warning.
- A pin without geometry stays a pin.
- A file without `VERSION` is read as version 5.8.

### Refused

- A file without a `MACRO`: technology comes from the [PDK package](pdk-package-format.md) and is not read from LEF.
- `SPACING`, `DESIGNRULEWIDTH` and `EXCEPTPGNET` after a `LAYER` in a `PORT` or `OBS`, `MASK` numbers, and placed vias.
- A `FOREIGN` with another orientation than `N`, or a second one. A `SITE` with a pattern.
- A `PATH` without a `WIDTH` after its `LAYER`, or with a sloped segment.
- A `POLYGON` with edges at other angles than 0, 45 and 90 degrees, one that touches itself and has edges at 45
  degrees, and one that winds around some area twice.
- Points in parentheses, statements in lower case, `&` aliases, and the timing and electrical statements that
  version 5.4 removed.
- A `MACRO` without `SIZE`, two macros or two pins with one name, and a statement that may stand once and stands twice.
- Names that differ only in case, if the file is older than 5.6, has no `VERSION` or says `NAMESCASESENSITIVE OFF`.
- Pin names with bus characters, if the file sets others than `[]`. An export always writes `[]`.
- A file without `END LIBRARY`, which may be cut off, or with anything but comments after it.
- An extension with the word `ENDEXT` inside a string, because a quote without its partner would hide the cells after
  the extension. A string with two backslashes before a quote, because it is not clear whether it ends there.
- Characters outside printable ASCII, except in comments and strings, and names that contain `;`, `#` or a quote.
- More than 512 MiB of text, 2^21 macros, pins and sites, 64 MiB of their names, 2^22 shapes, 2^24 points of
  polygons and paths, 8191 points in one of them, or 2^20 shapes and points that are made by `ITERATE`. A word of
  more than 2048 characters, or a string of more than 1 MiB.

### Layers

Every layer that a `PORT` or `OBS` uses needs a native layer, or has to be left out by name. Names are compared
exactly, and two LEF layers cannot become one native layer. If some are missing, the refusal lists all of them.
Layers that only the technology part defines need nothing.

## What an export writes

The abstract views of the chosen cells, in the order of their ids. The coordinates are those of the view, so
`ORIGIN` is minus the lower left corner of the outline. Importing the file into another library gives equal
abstracts, and the same design always gives the same bytes. A view that the format cannot hold is refused before
anything is written, for example one with a wire with flush ends or a name with a space.

The file has no technology part and no `UNITS`. Its lengths have up to three decimals. A program that takes its
database unit from another technology file needs at least 1000 units per micrometre there, or it rounds.

## Not covered

- Making an abstract from a layout, and replacing or removing one. A session can undo the import that added it.
- Comparing the technology part with the PDK package, or proving that an abstract fits its layout.
- Finding the native layer for a LEF layer from the PDK package, and reading several files in one import.
- Using abstracts in design rule checks, net extraction or LVS. These work on layouts and schematics.
- Tools for abstracts in the MCP server and the desktop app.
- DEF.

The results have not been compared with another program. The rules above come from knowledge of the format, and
have not been checked against the published reference text.
