# ADR 0004: Interface of the desktop app

- Status: proposed
- Date: 2026-12-23
- Spec: DESIGN_SPEC.md §5.4, §13
- Code: `apps/desktop` for the widgets, `crates/rendering` for everything else that the window does

## Decision

The desktop app uses `eframe` and `egui` 0.38.1 from crates.io, with the `glow` painter (OpenGL). A layout is
painted on the CPU into a picture, and the graphics card only shows that picture.

DESIGN_SPEC.md §5.4 plans SolidCraft's UI kit, theme and viewport crates. They need Rust 1.98, a patched
egui and a 1.9 GB repository, and SiliconCraft promises Rust 1.95. So they are not used for the first
version. This is not a decision against them.

### What is where

`crates/rendering` depends on no interface library. It has the drawing, the picking, the texts and `Viewer`,
which is all that the window remembers: the open layout, the view, the layers, the selection and the
sentences for the reader. `apps/desktop` has the command line, the search for a font, and one file of widgets
that pass events to `Viewer` and show what it answers. `apps/web` can use the same `Viewer`.

### Painting on the CPU

Which pixels a shape lights is decided with integers, over the full coordinate range. A graphics card works
with 32-bit floating point, so it could not promise that no shape is missing. The work for a picture is
limited by a number of steps and not by the size of the design, and what does not fit is striped. The same
code writes `--picture` files on a machine without a display.

This means that the "GPU-accelerated design viewport" of DESIGN_SPEC.md §13.2 is **not met**. A picture is
made again after every move and zoom. That takes about half a second for the densest views, and
CAPABILITIES.md has the numbers. 60 frames per second are not promised.

### glow or wgpu

The window only needs textured rectangles, and both painters draw those. Measured on an Intel Core Ultra 7
255H with Windows 11, with `cargo build --release -j 2` from nothing, while other builds ran:

| | glow | wgpu |
| --- | --- | --- |
| Packages from crates.io on Windows, macOS, Linux | 131, 135, 208 | 160, 156, 232 |
| Clean release build | 5 min 16 s | 7 min 42 s |
| Program | 8.4 MB | 15.1 MB |
| `cargo +1.95.0 check` | passes | passes |

glow needs OpenGL 2.0. Where that is missing, as in some remote desktops and virtual machines, the app
says so and names `--picture`. wgpu can use Direct3D 12, Vulkan and Metal there. The painter is one word in
`apps/desktop/Cargo.toml`, and the app's code does not depend on it.

### Fonts

One of egui's own fonts (`default_fonts`) is under the Ubuntu font licence, which `deny.toml` does not list. So
they are switched off, and SiliconCraft adds no font file. The app reads a font of the system: Segoe UI, Arial or Tahoma on
Windows, San Francisco, Helvetica or Arial on macOS, and DejaVu Sans, Liberation Sans or Noto Sans on
Linux. `--font` names another one. egui stops the program when a font of its own list is damaged, so each
file is tried apart from it first. If none works, the app ends and lists the files it tried. A character that
the font lacks is shown as its number.

## What a switch to SolidCraft's crates would touch

- `apps/desktop/src/ui.rs`, `fonts.rs` and the function that opens the window. Not the command line, and
  nothing in `crates/rendering` or below it.
- The root `Cargo.toml`: the git dependencies with their revision, and a `[patch]` section for the patched
  egui, because such a section does not come along with a git dependency.
- `rust-version`, from 1.95 to what SolidCraft needs, for the whole workspace or for the app alone.
- `deny.toml`: the git source, and the licences of what the UI kit brings.
- If the viewport draws on the graphics card, `crates/rendering` keeps deciding what is drawn. The `Camera`
  and `tessellate` are there for the triangles.

The widget tests find widgets by the names that a screen reader gets, so they stay if the names do.

## Alternatives considered

- **SolidCraft's crates now:** the interface of the Craft apps from the start, but every contributor would
  need the newer Rust and the large repository to build the workspace.
- **Triangles on the graphics card:** fast to move, but shapes smaller than a pixel vanish unless they get
  separate treatment, and a large design can fill the card's memory.
- **A browser interface first:** no window libraries, but projects are folders on disk, and the browser build
  has no storage yet.

## Consequences and open points

- `Cargo.lock` has 414 packages instead of 80, nearly all of them for the app. The other crates and the CLI
  build without them.
- A build without `--release` draws many times slower.
- The window has been opened on Windows 11 only.
- Still to be decided: a second painter for machines without OpenGL, drawing on another thread, and an icon.
