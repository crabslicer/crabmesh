# Development

You need a recent stable [Rust](https://rustup.rs).

```sh
cargo test --release --workspace
```

Without `--release` the same tests pass, but the one with 1.6 million triangles is slow.

The JavaScript module has its own tests. They need what the demo needs, below, and run with `bun run test` in `web`.

## Code style

Give code vertical space. A blank line goes between the steps of a function: around `if`, `match`, loops and other
statements of several lines, before the last expression, and between what a test sets up and what it asserts. Short lines
that belong together stay together, and so do a comment and what it is about. Fields and variants with a comment of their
own get a blank line before them.

## Run the demo

You also need [Bun](https://bun.sh).

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
cd web
bun install
bun run dev
```

`bun run build` puts the finished page in `web/dist`. It is only files, so any web host will do, in any folder. Every
push to `main` that passes the tests is published to [the demo's page](https://crabslicer.github.io/crabmesh/).

## Build for WASI

```sh
rustup target add wasm32-wasip1
cargo build --release --target wasm32-wasip1 -p crabmesh-cli
```

This gives `target/wasm32-wasip1/release/crabmesh.wasm`, the same command for any WASI runtime. It can only open files
in the folders that the runtime lets it see.
