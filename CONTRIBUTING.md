# Contributing to SiliconCraft

Thank you for helping. SiliconCraft is an early version: [CAPABILITIES.md](CAPABILITIES.md) lists what
works. [DESIGN_SPEC.md](DESIGN_SPEC.md) has the architecture and the milestones. Autosaves and portable
archives are left of the first one (M0), and work on the layout editor (M1) and circuit design (M2) is under way.

## Where to start

1. Read [DESIGN_SPEC.md](DESIGN_SPEC.md), at least §3 (design principles), §5 (architecture) and
   §18 (roadmap).
2. Read [AGENTS.md](AGENTS.md). Its licence and source rules apply to everyone, not only to AI agents.
3. Look for an open issue, or open one describing what you want to build before you start
   anything large.

## Finding work

Every planned crate exists. Functions awaiting implementation return `Refusal::NotImplemented`.
[ARCHITECTURE.md](ARCHITECTURE.md) maps the crates, their milestones and their stub counts.

```sh
# Every stub, with the spec section it implements:
git grep -n "Err(Refusal::not_implemented(" -- "*.rs"
# Stubs of one milestone, here M0:
git grep -n "TODO(M0" -- "*.rs"
```

Good first stubs are small and self-contained: `layout::symmetric_copy`,
`placement::hpwl`, or `synthesis::write_verilog`. Otherwise start with
M0 and M1 work. Later milestones depend on it.

To implement a stub:

1. Comment on its issue, or open one, so two people don't write the same function.
2. Read its DESIGN_SPEC.md section and its doc comment.
3. Replace the `Err(Refusal::not_implemented(..))` body. Return `Refusal::unsupported` for inputs
   you don't handle yet. Never panic.
4. Add tests: unit tests, plus property tests (proptest) for geometry invariants.
5. Update [CAPABILITIES.md](CAPABILITIES.md) and the stub count in [ARCHITECTURE.md](ARCHITECTURE.md).

## Building

You need Rust 1.95 or later (`rustup` installs it).

```sh
cargo build --workspace
cargo test --workspace
```

## Pull requests

Every PR:

- says what it is for and what changes for the person using SiliconCraft;
- includes tests for what it adds or fixes;
- passes the four commands below;
- records anything it brings in from elsewhere in [ATTRIBUTION.md](ATTRIBUTION.md);
- updates [CAPABILITIES.md](CAPABILITIES.md) when it adds or changes a capability;
- names its known limitations.

CI runs these commands, and checks that everything also compiles with Rust 1.95. The last command needs
`cargo install --locked cargo-deny` once.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --profile ci --workspace
cargo deny --workspace --all-features check
```

`main` only changes through pull requests, and a pull request merges (squash or rebase) once all
four CI checks pass and its review threads are resolved. CI runs on the project's own computers, and
those only start the maintainers' own branches. So the checks of a pull request from a fork do not
run. A maintainer reads your change and brings it in through a branch of this repository, with your
name on the commit. Please run the four commands above yourself and say what you ran. CI tests on
Windows and Linux; nothing is tested on macOS, so say so if you tried your change there.
Workflows may only use GitHub's own actions and the few third-party actions already in
`.github/workflows`, pinned to a full commit SHA.

AI-generated contributions are welcome and held to the same standard as any other.

## Licence

By contributing, you agree that your contribution is licensed under MIT OR Apache-2.0, at the
user's option, as described in [README.md](README.md#licence), without any additional terms or
conditions.
