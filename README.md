# mscribe

A Markdown reader and editor for macOS.

![mscribe in Split view: Markdown source on the left, the rendered page with a chart and a table on the right](docs/screenshots/01-split.png)

- **Open any folder.** Add as many folders as you like, from anywhere on your Mac.
  The sidebar lists the Markdown and other text files inside them (notes, code,
  config files), and you can create, rename, duplicate, move and trash files there.
- **Read wide content comfortably.** Choose a readable, wide or full reading width;
  tables that are still too wide scroll sideways, or open in their own window.
- **Edit your way.** Edit, Split or Read (⌘1–⌘3, or ⌥⌘1–⌥⌘3). Source and preview side by side, scrolling together, or switch
  between them in one view. Optional Vim mode, by way of a built-in Neovim. Syntax highlighting for code in 35 languages, in the editor and in
  fenced code blocks.
- **Find anything.** ⌘F finds in the source and the rendered text at once, with
  match case, whole word and regular expressions; ⌘G and ⇧⌘G step through matches.
- **Tabs, windows and side by side.** Several documents per window in tabs, two
  side by side (⌘\\), and as many windows as you like. Quit and reopen, and they're
  all back where you left them.
- **Make it yours.** Settings (⌘,) for text size, reading and code fonts, and line
  spacing. Menus and shortcuts follow macOS conventions.
- **Bring your colors.** Built-in light and dark themes, and you can import
  macOS Terminal themes (`.terminal` files): see [Themes](#themes).

mscribe is written in Rust with [GPUI Kit](https://gpui-kit.com).

## Screenshots

Wide tables scroll sideways, or open in their own window:

![A 19-column sowing calendar in Read view, cut off on the right, with "Open in Window" below it](docs/screenshots/02-wide-table.png)

Folders in the sidebar, and two documents side by side, each with its own tabs:

![The sidebar with two folders expanded, a recipe rendered on the left and Rust source on the right](docs/screenshots/03-sidebar-tabs.png)

Find searches the source and the rendered page together; the current match is inverted in both:

![Find for "build" with match 2 of 5 highlighted in the source and the preview](docs/screenshots/04-find.png)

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
./scripts/build-neovim.sh   # for Vim mode; once, a few minutes
./scripts/install.sh
```

`build-neovim.sh` builds the Neovim that Vim mode runs and needs **CMake**
(`brew install cmake`). `install.sh` puts it inside the app, so if you build it
later, run `install.sh` again. Skip it if you don't want Vim mode; mscribe then
uses an `nvim` installed in `/opt/homebrew/bin` or `/usr/local/bin` (Homebrew's),
found when you turn Vim on, with no reinstall. With neither, the Vim setting stays
off and says why.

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

`vendor/gpui-base` is a lightly patched copy of one GPUI Kit crate (for Split
view's scroll sync, Vim's typing and a few fixes); `vendor/README.md` explains the
changes. The tests for Vim mode run against Neovim, and are skipped if there's none:
run `scripts/build-neovim.sh` first (debug builds and the tests find it in
`vendor/neovim`), or have `nvim` installed.

The help pages (Help → mscribe Help) are the Markdown files in `help/`. `install.sh`
copies them into the app, and mscribe opens them read-only; a test checks that every
link between them leads to a page.

## Tips

The Mac App Store version has **mscribe → Leave a Tip…**, through Apple's In-App
Purchase (`crates/mscribe-store`, the `tip-jar` feature, which only
`scripts/app-store.sh` turns on). A copy you build yourself has no tip jar; debug
builds show it with sample tips that charge nothing.

## Vim mode

Vim mode is off by default. Turn it on in **Settings → Editor**. It's real Vim:
mscribe runs its own copy of [Neovim](https://neovim.io) behind the editor and
sends it your keys, so motions, operators, text objects, counts, `.`, macros,
registers, marks, Visual, Visual Line and Visual Block modes, `:s`, `:g`, `:normal`
and the rest work as they do in Vim. It doesn't use a Vim or Neovim you have
installed, or your configuration.

**How it fits into mscribe:**

- **Saving and closing** are mscribe's: `:w` saves the document, `:q` closes its
  tab (asking about unsaved changes), and `:wq`, `:x`, `ZZ` and `ZQ` do what you'd
  expect. `:w other.md` is refused, and `:e` and `gf` don't open other files.
- **Links:** `gx` opens the link under the cursor as clicking it in the preview
  does, by the same rules: apps and scripts are only shown in Finder, and links
  that hand off to other apps ask first.
- **Windows:** Ctrl-W `h` / `l` / `w` move between the sides of a split window,
  and Ctrl-W `v` or `:vsplit` splits it. mscribe splits side by side only, so
  Ctrl-W `s` and `:split` say so instead.
- **Clipboard:** yanks, deletes and puts use the macOS clipboard, as with
  `clipboard=unnamedplus`. Turn that off in Settings to keep them inside Vim;
  `"+` and `"*` always use the clipboard. ⌘C copies a Visual selection, and ⌘V
  pastes.
- **Undo:** `u`, Ctrl-R and ⌘Z undo whole Vim changes.
- **Scrolling:** `zz`, `zt`, `zb`, Ctrl-E, Ctrl-Y and paging move the view, and
  `H`, `M` and `L` go to what's on screen.
- **The mouse:** click to move the cursor; drag to select, and the selection is
  Visual mode's (the next key acts on it).
- **Typing:** input methods, dead keys and press-and-hold accents work in Insert
  mode and on the command line.
- **History:** `:` and `/` keep their history between launches, unless you turn
  that off in Settings.
- Tabs are 2 columns wide, and the Tab key types spaces (Ctrl-V Tab types a tab),
  as in the editor.

**In the preview** (the Read view, or the preview side of Split view), Vim keys
read rather than edit, as in `less`: `j k` and Ctrl-E / Ctrl-Y scroll a line,
Ctrl-D / Ctrl-U half a page, Ctrl-F / Ctrl-B or Space a page, `gg G` go to the
top and bottom, `/` opens the find bar and `n N` step through matches. `i` switches
to the Edit view, typing where you were reading. Nothing else changes the text.
The status bar shows **READ**.

**Not included:** a `vimrc` or `init.lua`, plugins, `:help`, diff mode, and
Neovim's own windows, tabs and terminal.

**About the Neovim in mscribe:** it's built from Neovim's release source by
`scripts/build-neovim.sh`, without the two libraries Neovim's own builds include
under the LGPL (terminal support and diff mode, which mscribe doesn't use);
`vendor/neovim-patches/README.md` lists the changes. Its version reads
`v0.13.0-mscribe`. It runs with no configuration, plugins, modelines, swap or
history files of its own, no runtime files but its own, and no server socket, so neither a document nor another
program can make it do anything. What you type is another matter: like any Vim, it
can run shell commands (`:!`) and read and write files (`:r`, `writefile()`), with
mscribe's access to your files (in the App Store build, only inside mscribe's
sandbox). It reads the clipboard only when it pastes from it, and never what a
password manager marks as private.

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
`vendor/`), Lucide icons (ISC), the Young Serif font (SIL Open Font License,
`assets/fonts/OFL.txt`), the Tree-sitter grammars used for syntax
highlighting (MIT or Apache-2.0), and Neovim for Vim mode (Apache-2.0 and the Vim
license, `assets/licenses/neovim-LICENSE.txt`, with libraries under MIT-style
licenses; built without its LGPL ones).

## Contributing

Contributions will need a contributor license agreement, so that contributed code can
be included in the App Store build. Details will follow before outside contributions
are accepted.
