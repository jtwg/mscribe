# mscribe

A Markdown reader and editor for macOS.

- **Open any folder.** Add as many folders as you like, from anywhere on your Mac.
  The sidebar lists the Markdown and other text files inside them (notes, code,
  config files), and you can create, rename, duplicate, move and trash files there.
- **Read wide content comfortably.** Choose a readable, wide or full reading width;
  tables that are still too wide scroll sideways, or open in their own window.
- **Edit your way.** Source and preview side by side, scrolling together, or switch
  between them in one view. Optional Vim keys, including search and replace
  (`:%s/…/…/g`). Syntax highlighting for code in 35 languages, in the editor and in
  fenced code blocks.
- **Find anything.** ⌘F finds in the source and the rendered text at once, with
  match case, whole word and regular expressions; ⌘G and ⇧⌘G step through matches.
- **Make it yours.** Settings (⌘,) for text size, reading and code fonts, and line
  spacing. Menus and shortcuts follow macOS conventions.
- **Bring your colors.** Built-in light and dark themes, and you can import
  macOS Terminal themes (`.terminal` files): see [Themes](#themes).

mscribe is written in Rust with [GPUI Kit](https://gpui-kit.com).

## Installing

mscribe is currently installed by building it from source. It takes a few
minutes and installs a normal Mac app in your Applications folder.

### 1. Install the tools (once)

- **Xcode**, from the App Store. Open it once and accept the license. mscribe
  needs Xcode's Metal compiler to build its graphics; the smaller Command Line
  Tools alone are not enough. If the build later reports a missing Metal
  toolchain, run `xcodebuild -downloadComponent MetalToolchain`.
- **Rust**: follow the one-line installer at [rustup.rs](https://rustup.rs).
  mscribe pins the Rust version it needs (in `rust-toolchain.toml`), and `rustup`
  downloads it automatically the first time you build.

### 2. Build and install

```sh
git clone https://github.com/jtwg/mscribe.git
cd mscribe
./scripts/install.sh
```

This builds `mscribe.app` and installs it in `~/Applications`. Open it from
Launchpad, Spotlight or that folder, and keep it in the Dock if you like. Because
you built it yourself, macOS opens it without any security warning.

Options: `--dest /Applications` installs for all users of the Mac, and
`--no-install` only builds `dist/mscribe.app`.

### 3. Open Markdown files with mscribe (optional)

To make mscribe the app that opens `.md` files when you double-click them:
select any `.md` file in Finder, choose **File → Get Info**, pick **mscribe** under
**Open with**, and click **Change All…**.

You can also drop a file onto mscribe's Dock icon to open it, or drop a folder
to add it to the sidebar.

### Updating

```sh
cd mscribe
git pull
./scripts/install.sh
```

### Uninstalling

Delete `mscribe.app` from `~/Applications`. Your settings and imported themes are
in `~/Library/Application Support/mscribe`; delete that folder too to remove
everything. mscribe never changes your Markdown files or folders on its own.

### For developers

`cargo run` starts a debug build from the source folder (`cargo run -- notes.md`
opens a file), and `cargo test` runs the tests. Run these from inside the cloned
folder, so the pinned Rust version is used. Run `cargo fmt` before committing;
`rustfmt.toml` sets the code style.

`vendor/gpui-base` is a lightly patched copy of one GPUI Kit crate, which Split
view's scroll sync needs; `vendor/README.md` explains the change.

## Themes

mscribe can take its colors from a macOS Terminal theme. In **Settings → Appearance**,
click **Import Terminal Theme…** and choose a `.terminal` file. Text, headings, links
and code are colored from the theme's palette.

To get a theme file:

- **From Terminal:** in Terminal, choose **Settings → Profiles**, select a profile,
  then click **⋯** below the list and choose **Export…**.
- **Online:** many people share Terminal themes as `.terminal` files.

mscribe only reads the colors from a theme file. A `.terminal` file can also contain
a command that Terminal runs when you double-click the file, so don't open
downloaded theme files in Terminal unless you trust them; importing them into
mscribe is safe.

If a theme's text is hard to read, turn on **Brighten dim theme text**.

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
and GPUI (Apache-2.0; one GPUI Kit crate is included, with a small change, in
`vendor/`), Lucide icons (ISC) and the Tree-sitter grammars used for syntax
highlighting (MIT or Apache-2.0).

## Contributing

Contributions will need a contributor license agreement, so that contributed code can
be included in the App Store build. Details will follow before outside contributions
are accepted.
