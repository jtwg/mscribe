# mscribe

A Markdown reader and editor for macOS.

![mscribe in Split view: Markdown source on the left, the rendered page with a chart and a table on the right](docs/screenshots/01-split.png)

- **Open any folder.** Add as many folders as you like, from anywhere on your Mac.
  The sidebar lists the Markdown and other text files inside them (notes, code,
  config files), and you can create, rename, duplicate, move and trash files there.
- **Read wide content comfortably.** Choose a readable, wide or full reading width;
  tables that are still too wide scroll sideways, or open in their own window.
- **Edit your way.** Edit, Split or Read (⌘1–⌘3, or ⌥⌘1–⌥⌘3). Source and preview side by side, scrolling together, or switch
  between them in one view. Optional Vim keys, including search and replace
  (`:%s/…/…/g`). Syntax highlighting for code in 35 languages, in the editor and in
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

## Vim mode

Vim mode is off by default. Turn it on in **Settings → Editor**. It's a Vim
built into mscribe, not a connection to an installed Vim or Neovim, and it covers
the everyday commands rather than all of Vim.

**In the editor:**

- **Modes:** Normal, Insert, Visual and Visual Line, with counts (`3dw`, `5j`).
- **Motions:** `h j k l`, `w b e` and `W B E`, `0 ^ $`, `gg G`, `{ }`, `%`,
  `f F t T` with `;` and `,`, and searching with `/ ? n N * #`.
- **Operators:** `d c y > <` with motions and text objects, plus `dd cc yy`,
  `x X s S D C Y r J ~ p P`, and `o O i a I A` to start typing.
- **Text objects:** words (`iw aw iW aW`), quotes (`i" a" i' a' ` and backticks)
  and brackets (`i( a( ib i[ i{ iB i<` and their `a` forms).
- **Commands:** `:w`, `:q`, `:q!`, `:wq` / `:x`, `:noh`, `:12` or `:$` (go to a
  line), and `:s/…/…/` with Vim-style patterns and flags, over a range (`%`, `12,20`,
  `.,$`, `'<,'>`, with `+N` / `-N`). `:` and `/` keep a history (↑ ↓), remembered
  between launches unless you turn that off in Settings.
- **Undo:** `u`, Ctrl-R and ⌘Z undo whole Vim changes.
- **Paging:** Ctrl-D, Ctrl-U, Ctrl-F and Ctrl-B, in Normal and Visual mode.
- **Ctrl-G** shows the file, its line count and your position.
- **Windows:** Ctrl-W `h` / `l` / `w` move between the sides of a split window, and
  Ctrl-W `v` splits it. `:q` closes the document's tab.

**In the preview** (the Read view, or the preview side of Split view), Vim keys
read rather than edit, as in `less`: `j k` and Ctrl-E / Ctrl-Y scroll a line,
Ctrl-D / Ctrl-U half a page, Ctrl-F / Ctrl-B or Space a page, `gg G` go to the
top and bottom, `/` opens the find bar and `n N` step through matches. `i` switches
to the Edit view, typing where you were reading. Nothing else changes the text.
The status bar shows **READ**.

**Not included:**

- `.` (repeat), macros (`q`, `@`), marks (`m`, `` ` ``, `'`) and named registers
  (`"a`). Yanks and deletes share one register, separate from the system
  clipboard (use ⌘C and ⌘V for that).
- Visual Block mode: Ctrl-V selects whole lines, like `V`.
- `gj` / `gk` by wrapped line: `j` and `k` move by line in the file.
- Most other `:` commands: no `:e`, `:set`, `:split`, `:g`, `:normal`, `:d` or `:m`
  on ranges, and no `:help`.
- Insert-mode commands such as Ctrl-W, Ctrl-R and Ctrl-O.
- A `.vimrc`, key remapping and plugins.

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
`assets/fonts/OFL.txt`) and the Tree-sitter grammars used for syntax
highlighting (MIT or Apache-2.0).

## Contributing

Contributions will need a contributor license agreement, so that contributed code can
be included in the App Store build. Details will follow before outside contributions
are accepted.
