<div align="center">
  <a href="https://crabslicer.github.io/crabmesh/">
    <img src="docs/logo.svg" alt="" width="180">
  </a>
  <h1>CrabMesh</h1>
  <p><strong>Turns STL, OBJ and 3MF into small GLB files, and takes their picture. In the browser, on servers and on the command line.</strong></p>

  <p>
    <a href="https://github.com/crabslicer/crabmesh/actions/workflows/demo.yml"><img src="https://img.shields.io/github/actions/workflow/status/crabslicer/crabmesh/demo.yml?branch=main&label=tests" alt="Tests"></a>
    <a href="#licence"><img src="https://img.shields.io/badge/licence-MIT_or_Apache--2.0-e2562c" alt="Licence: MIT or Apache-2.0"></a>
  </p>

  <p>
    <a href="https://crabslicer.github.io/crabmesh/"><strong>Try the demo</strong></a> ·
    <a href="#features"><strong>Features</strong></a> ·
    <a href="#large-files-little-memory"><strong>Memory</strong></a> ·
    <a href="#where-it-stands"><strong>Status</strong></a> ·
    <a href="docs/development.md"><strong>Development</strong></a>
  </p>
</div>

<br>

CrabMesh is one Rust library that does what usually takes three.js, glTF-Transform and a headless Chrome. It needs no
browser, no graphics card and no C++ code, so it runs wherever Rust or WebAssembly does.

> [!IMPORTANT]
> CrabMesh is new. It has been tried on a handful of models, on macOS and in Chrome. Nothing is published to crates.io
> or npm yet.

## Why CrabMesh?

- **No heavy sandbox:** a thumbnail comes from a small software renderer, not from Chrome in a container. The command is
  one file of about 1.5 MB.
- **Convert in a web page:** the same code is about 400 kB of WebAssembly, compressed, and the model never leaves the
  computer.
- **Little memory:** large STL files are simplified while they are read, so they never have to fit in memory.
- **Small files:** triangles are reduced, positions quantized and everything packed with meshopt, which three.js and
  model-viewer can read.
- **Files from strangers:** broken input gives an error, not a crash. The tests damage a GLB one byte at a time to check.

## Quickstart

[Open the demo](https://crabslicer.github.io/crabmesh/) and drop in an STL, OBJ or 3MF file.

On the command line:

```bash
cargo install --git https://github.com/crabslicer/crabmesh crabmesh-cli
crabmesh convert part.stl part.glb --thumbnail part.png
crabmesh thumbnail part.glb part.png --orbit '30deg 70deg auto'
```

`--style edges` draws lines along corners, which makes holes and steps much clearer on technical parts, and `--style mesh`
outlines every triangle. `--color '#e2562c'` colours models that have no colours of their own, and `--smooth` shades
curved surfaces as curved. They change the picture, not the GLB.

`--orbit` takes a camera as model-viewer writes it, or `front`, `back`, `left`, `right`, `top`, `bottom` or `iso`.
Several of them fit in one picture, and `turntable` makes an animated PNG of one full turn:

```bash
crabmesh thumbnail part.stl sheet.png --views iso,front,right,top
crabmesh turntable part.stl turn.png --frames 48 --seconds 4
```

`info` measures a file without converting it, and `--json` gives the same to other programs. Lengths from 3MF are in
millimetres. STL and OBJ don't say which unit they use, so theirs are left as they are:

```console
$ crabmesh info gear.stl
Triangles   1152
Size        79.70 x 80.00 x 14.00
Area        13720.54
Volume      52838.96
Watertight  yes
```

An OBJ gets its colours from its MTL, and images from the folder that the MTL is in:

```bash
crabmesh convert chair.obj chair.glb --mtl chair.mtl
```

From a 3MF you get everything on the build plate, in place and in colour. Z points up in 3MF, so it is turned the way
glTF wants it; for other files, say `--up z` if that is what they use.

`crabmesh --help` lists the rest.

From Rust, after `cargo add --git https://github.com/crabslicer/crabmesh crabmesh`:

```rust
use crabmesh::{Format, RenderOptions, Simplify, glb, parse, render_png};

let mut model = parse(&bytes, Format::Obj, None)?;
model.optimize(Simplify::Auto);

let file = glb::write(&model, true);
let picture = render_png(&model, &RenderOptions::default())?;
```

For large files, give the pieces to a `Reader` instead of calling `parse`, and they are simplified on the way.

From JavaScript, with the module that `web/build-engine.sh` makes:

```js
import init, { Reader } from './engine/crabmesh_web.js';

await init();

const reader = new Reader(file.name, undefined, true); // materials of an OBJ, and whether to simplify
for (const image of images) reader.addImage(image.name, new Uint8Array(await image.arrayBuffer())); // only for OBJ
for await (const piece of file.stream()) reader.push(piece);

const model = reader.finish(); // or finish(true) when Z is up
const glb = model.toGlb(true);
model.setLook('edges', '#e2562c', false); // style, colour, smooth
const png = model.toPng(800, 600, '30deg 70deg auto');
const { size, area, volume, watertight } = model; // of the original, before simplifying
model.free();
```

## Features

**Reads**

| Format | What is read |
|---|---|
| **STL** | Binary and text. |
| **OBJ** | Polygons of any shape, normals, and colours, opacity, metalness, roughness and images from an MTL file. Colours that scanners give to points. |
| **3MF** | Everything on the build plate, in place: copies, assemblies, mirrored parts and projects of several files. All units, as millimetres. Colours for objects, triangles and corners, also mixed and layered ones, and images. |
| **Beam lattices in 3MF** | Rods and balls with their radii, ends and colours, also when they are cut off at another shape. Up to about a million. |
| **OrcaSlicer and Bambu Studio projects** | The filament colour of each object and part, and colours painted on with the brush. Modifiers, negative parts and support shapes are left out. |
| **GLB** | Its own files, and those of others, with their colours and images. Other textures, skins and animations are ignored. |

**Converts to GLB**

- Simplifies STL, OBJ and 3MF while they are read, so that large files need [little memory](#large-files-little-memory).
- Welds, simplifies and reorders triangles. By itself it decides how many to keep; you can also give a share, or keep all.
- Quantizes positions and compresses with meshopt, or writes plain GLB for readers without it.
- Keeps borders between colours in place, so that no cracks open, and colours and images where they belong.
- Puts PNG and JPEG images in the file as they are.
- Turns models with Z up the way glTF wants them.

**Takes pictures**

- PNG with a transparent background, up to 4096 × 4096 pixels, with smooth edges and a soft floor shadow.
- Styles: solid, solid with edges, and mesh lines.
- A colour for models without one, and smooth shading that keeps corners sharp.
- Any camera, written as in model-viewer, or front, back, left, right, top, bottom and iso.
- Up to 16 views in one picture, and turntables as animated PNG.

**Measures**

- Triangles, size, surface area, volume and whether the model is watertight, all of the original file. Beam lattices get
  no area or volume, since their rods run into each other.
- STL of any size in about 2 MB of memory, and an OBJ of 84 MB in 16. As text, or as JSON for other programs.

**Runs**

- As a Rust library, a command, a WASI module and a JavaScript module for browsers.
- In the [demo](https://crabslicer.github.io/crabmesh/), where you turn the model by dragging, change its look, and save the GLB and pictures.
- On files from strangers: broken ones give an error, and small ones that unpack to something huge are refused.

## Large files, little memory

The most memory in use while converting one STL, and the time it took, on an Apple silicon Mac. The other column is
three.js and glTF-Transform under Bun, with the same settings.

| STL | three.js + glTF-Transform | CrabMesh |
|---|---|---|
| **59 MB**, 1.2 million triangles | 576 MB, 1.1 s | 95 MB, 0.6 s |
| **235 MB**, 4.7 million triangles | 1739 MB, 3.6 s | 269 MB, 2.1 s |
| **100 MB**, a noisy surface | 919 MB, 2.4 s | 142 MB, 1.3 s |
| **100 MB**, noisy, triangles in random order | 894 MB, 3.1 s | 410 MB, 3.4 s |

As WebAssembly, the 235 MB file took 167 MB in Chrome.

The trick is to simplify every 500,000 triangles as they arrive, with the border of each block locked so that no cracks
open. Only what is left is kept for a last pass over the whole model. That works best when neighbouring triangles are
near each other in the file, as they usually are; the last row is what happens when they are not. With `--simplify none`
every triangle is kept, and needs its memory.

OBJ and 3MF are simplified the same way. For the same model of 2.2 million triangles, before and after that was added:

| | All at once | While reading |
|---|---|---|
| **OBJ**, 84 MB | 401 MB | 132 MB |
| **OBJ with smooth normals**, 167 MB | 683 MB | 164 MB |
| **OBJ with flat normals**, 168 MB | 2181 MB | 247 MB |
| **3MF**, 34 MB | 218 MB | 194 MB |
| **3MF**, 81 MB, 5.2 million triangles | 519 MB | 365 MB |

3MF gains least, since the file and its untouched meshes have to stay in memory: it only tells where objects go after
listing them. For an OBJ it is the points and normals that stay, since any later face may refer to them.

## What's in this repository

| | |
|---|---|
| **[`crabmesh`](crates/crabmesh)** | The library: reads STL, OBJ, 3MF and GLB, simplifies, writes GLB, draws PNG. |
| **[`crabmesh-cli`](crates/cli)** | The `crabmesh` command. Also builds for WASI. |
| **[`crabmesh-web`](crates/web)** and **[`web/`](web)** | The library for JavaScript, and the browser demo. |

The library keeps no global state and touches no files or network.

## Where it stands

Everything under [Features](#features) works today. Not there yet:

- [ ] More models, systems and browsers to try it on ([#7](https://github.com/crabslicer/crabmesh/issues/7))
- [ ] Packages on crates.io ([#1](https://github.com/crabslicer/crabmesh/issues/1)) and npm ([#2](https://github.com/crabslicer/crabmesh/issues/2))
- [ ] Ready-made downloads of the command ([#3](https://github.com/crabslicer/crabmesh/issues/3))
- [ ] GLB files with Draco, and with sparse or empty accessors ([#4](https://github.com/crabslicer/crabmesh/issues/4))
- [ ] glTF files that are not GLB ([#5](https://github.com/crabslicer/crabmesh/issues/5))
- [ ] PLY and AMF files ([#6](https://github.com/crabslicer/crabmesh/issues/6))

STEP files need a CAD kernel, and are not planned.

## Development

```bash
cargo test --release --workspace
```

[docs/development.md](docs/development.md) shows how to run the demo and build for WebAssembly.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. In short: use it in anything, open or closed, and keep
the licence text with it. Unless you say otherwise, what you contribute is offered under both.

## Thanks

To Arseny Kapoulkine for [meshoptimizer](https://github.com/zeux/meshoptimizer), and to
[meshopt-rs](https://github.com/yzsolt/meshopt-rs), its port to Rust, which does the hard part here.
