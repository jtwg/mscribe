# mscribe

A Markdown reader and editor for macOS.

- **Open any folder.** Add as many folders as you like, from anywhere on your Mac.
  mscribe shows the Markdown files inside them and never moves or copies anything.
- **Read wide content comfortably.** Choose a readable, wide or full reading width;
  tables that are still too wide scroll sideways, or open in their own window.
- **Edit your way.** Source and preview side by side, or switch between them in one view.
  Optional Vim keys, including search and replace (`:%s/…/…/g`).
- **Bring your colors.** Built-in light and dark themes, and you can import
  macOS Terminal themes (`.terminal` files).

mscribe is written in Rust with [GPUI Kit](https://gpui-kit.com).

## Building from source

Requirements: macOS, Xcode (for the Metal shader compiler) and
[Rust](https://rustup.rs). The Rust version is pinned in `rust-toolchain.toml`
and installed automatically by `rustup`.

```sh
git clone https://github.com/jtwg/mscribe.git
cd mscribe
cargo run --release
```

Run the tests with `cargo test`.

## License

mscribe is **source-available** under the
[Functional Source License, Version 1.1, MIT Future License](LICENSE.md) (FSL-1.1-MIT).

In short, and the license text is what counts: you may use, read, modify, build and
share mscribe for any purpose except offering it, or something substantially like it,
as a **competing commercial product or service**. Personal use, use at work, education
and research are all fine. Each release automatically becomes available under the
**MIT license two years after it is published**.

The supported, signed build will be available on the Mac App Store.

mscribe uses third-party libraries under their own licenses, including GPUI Kit
and GPUI (Apache-2.0).

## Contributing

Contributions will need a contributor license agreement, so that contributed code can
be included in the App Store build. Details will follow before outside contributions
are accepted.
