[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![release](https://img.shields.io/github/v/tag/Remade-With-Rust/freehold-fig)](https://github.com/Remade-With-Rust/freehold-fig/tags)
[![pure Rust](https://img.shields.io/badge/pure-Rust-b7410e.svg)](#release-status)
[![remade with rust](https://img.shields.io/badge/remade--with--rust-portfolio-orange.svg)](https://github.com/remade-with-rust)

### In The Wild
> [MATA Network](https://mata.network) ships Freehold Fig as part of its default creative toolkit, providing sovereign resources in a distributed cloud.

Freehold tools run locally and keep files on the user's machine: no account and no upload. Freehold Fig runs as a desktop app, and an agent can drive it over its CLI and its MCP server.

MATA builds Freehold into its tooling. **Download:** Windows and Apple silicon Mac builds, with SHA-256 checksums, are on [mata.network/freehold/#fig](https://mata.network/freehold/#fig) and on this repo's [Releases](https://github.com/Remade-With-Rust/freehold-fig/releases) page.

# Freehold Fig

## UI and UX screens, components and prototypes.

Freehold Fig is a design tool for interface screens, components and prototypes, with layouts and plugins. It is written in pure Rust. It saves `.free-fig` and exports SVG, PNG, JPEG, WebP, PDF and icons.

## On Remade With Rust crates

Round -3 moved Fig's JPEG decoder, its rasteriser and its SVG import. Old house commit against new, on every input below. **The trade-offs are in the table too.**

| component | replaced | gated on | result | trade-off |
|---|---|---|---|---|
| `rusty_jpeg` 0.4.14 | rusty_jpeg 0.4.8 | 2,442 JPEGs; encoder on 1,970 pictures | 0 lost, 0 panics, every intact file identical; 51 open only now (arithmetic-coded and damaged files 0.4.8 refused); q90 encode PSNR mean +0.009 dB | past a cut, damaged files are filled grey instead of decoded from zero bits; bad Huffman codes still go to zune-jpeg; 12-bit and two-component files stay refused. At q75 the worst encode is -1.25 dB, on a 639-byte picture |
| `rusty_raster` 0.1.7 | rusty_raster 0.1.4 | `raster_gate`: 116 page renders | 116/116 identical | adds one audited `unsafe` (zeroed allocation) |
| `rusty_svgtree` 0.2.0 | usvg 0.48 | 950 SVGs (928 real, 22 from Fig's corpus), compared as layers and as renders | 948 identical; none lost; none opens in only one build. The 2 that differ are both closer to the file (inherited gradient stops; a `font-family` set on the `svg` element, as browsers apply it) | Fig works around two rusty_svgtree gaps: stale absolute transforms in bounding-box patterns and masks, and a separate copy per pattern use (tiles now cached by content). SVG text now imports even when the stand-in font is missing |

usvg, resvg, svgtypes, simplecss and jpeg-decoder leave the build.

## Release status

- **Alpha:** expect rough edges and keep copies of important files. Release builds are not code-signed yet, so Windows SmartScreen and macOS Gatekeeper warn on first launch.
- **Permissive licence:** MIT OR Apache-2.0.
- **Pure Rust:** the app, its CLI and every house crate in the table are written in Rust.
- **Signed releases:** every release is a signed `freehold-fig-*` tag. This one is `freehold-fig-v0.16.0-3`.
- **Built and tested:** `build-freehold -Test` on the tag's commit: 5,088 passed, 0 failed, 12 ignored. wasm32 check passes.
- **Binary scan:** `scan-binary` found no third-party brand names or links in either program.
- **Supply chain:** `cargo audit` on round -2: 688 crates, 0 vulnerabilities, 6 allowed warnings. `cargo deny` advisories, bans, licences and sources: ok.
- **Gated before it moved:** before each crate move, the old build and the new one ran side by side on the same files. Anything the new crate lost is in the table above, with the fallback that was kept or the reason none was.

## Drive it from an agent

Every Freehold CLI has the same shape:

```sh
freehold-fig-cli commands [FILTER]            # every command, its id and its parameters
freehold-fig-cli describe <command-id>        # one command's full parameter schema
freehold-fig-cli run --in app.free-fig --cmd '<command-id>={...}'
freehold-fig-cli script steps.jsonl --in app.free-fig --save app.free-fig
freehold-fig-cli mcp                          # MCP server on stdio, headless
```

Commands are the API: the menu items are thin wrappers over the same command ids. Read `commands` first rather than guessing ids. A headless session's work is lost when the process exits unless you save.

**MCP.** `freehold-fig-cli mcp` serves Fig's commands on stdio, headless by default. With `--attach` it is a client of the running app's control channel. That channel is off unless the app is started with `--control`, and every connection needs the token in `%USERPROFILE%\.freehold-fig\control-<port>.token`. The server is named `freehold-fig`. Check `freehold-fig-cli mcp --help` for file-access roots.

## Build from a tag

Build from the latest `freehold-*` tag. Its `Cargo.toml` takes the craft-libs crates from folders beside it (the `[patch."https://github.com/storytold/craft-libs"]` section, and `[patch.crates-io]` for vendored crates): `../craft-libs` (tag `freehold-craft-libs-c5a1cbf-3`). Each is a tag of [freehold-craft-libs](https://github.com/Remade-With-Rust/freehold-craft-libs); check them out beside the tool before you build.

```sh
git clone https://github.com/Remade-With-Rust/freehold-fig
git -C freehold-fig checkout freehold-fig-v0.16.0-3
git clone https://github.com/Remade-With-Rust/freehold-craft-libs craft-libs
git -C craft-libs checkout freehold-craft-libs-c5a1cbf-3
cd freehold-fig
cargo build --release --locked
```

Official releases also set the optional `CRAFT_FONTS_DIR` build input to a craft-fonts checkout; NOTICE lists the fonts that embeds. LICENSE-MIT, LICENSE-APACHE and NOTICE are on the tag.

## The Remade With Rust ecosystem

<!-- ORG BOILERPLATE — keep identical across repos -->

**Remade With Rust** is an initiative by **[Mata Network](https://www.mata.network/)**
to rebuild essential C and C++ tools in Rust — for the memory safety, the
predictable performance, and the freedom of a permissive license. Each project
keeps the wire protocols and file formats people already use, in Rust code
you can depend on.

We build the core in the open, test it against real files, and open-source it
so the community can extend it. No copyleft. No surprises. Just the tools we rely on, made faster and
safer.

| Project | What it is |
|---|---|
| 🎬 **[remade_ffmpeg_rs](https://github.com/Remade-With-Rust/remade_ffmpeg_rs)** | **Our FFmpeg alternative.** Drop-in `ffmpeg` and `ffprobe` binaries — demux → decode → filter → encode → mux, rebuilt as composable Rust crates with **zero GPL/LGPL**. Apache-2.0. `rusty_h264` is its H.264 codec. |
| 🧠 **[FFAI](https://github.com/Remade-With-Rust/FFAI)** | **Our sister project: media *for* AI.** "The AI media toolkit, remade with rust." Embedded ASR + TTS (**Mercury**), OCR (**Carmenta**) and vision-language captioning (**Argus**) behind an ffmpeg-style, swap-by-name architecture — no Python, no CUDA. MIT OR Apache-2.0. |
| 🌐 **[Mata Network](https://www.mata.network/)** | **The home page.** *"Stop sacrificing your privacy for convenience."* Sovereign, self-hostable privacy infrastructure — wallet & identity, password manager, contact manager, and a browser extension that stops information leaking as you browse. Remade With Rust is its open-source arm. |

→ All projects: **[github.com/Remade-With-Rust](https://github.com/Remade-With-Rust)**

<!-- /ORG BOILERPLATE -->

## License

MIT OR Apache-2.0, at your option ([LICENSE-MIT](https://github.com/Remade-With-Rust/freehold-fig/blob/freehold-fig-v0.16.0-3/LICENSE-MIT), [LICENSE-APACHE](https://github.com/Remade-With-Rust/freehold-fig/blob/freehold-fig-v0.16.0-3/LICENSE-APACHE)).

Copyright notices for all code in this app, including code it builds on, are kept unchanged in the licence files and [NOTICE](https://github.com/Remade-With-Rust/freehold-fig/blob/freehold-fig-v0.16.0-3/NOTICE) on every release tag. Other projects' names and logos were removed from this build.

Third-party material bundled with the program is listed in [NOTICE](NOTICE), with the per-item list in ATTRIBUTION.md. The licence files are on the tag.

## About Mata Network

Freehold Fig is part of the [remade-with-rust](https://github.com/remade-with-rust)
portfolio from [Mata Network](https://www.mata.network/): the default creative
toolkit for MATA's sovereign, distributed cloud.
