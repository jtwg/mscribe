# mscribe's changes to Neovim

mscribe's Vim mode is a bundled Neovim (`Contents/Helpers/nvim`), built by
`scripts/build-neovim.sh` from Neovim's v0.13.0 release source with these
changes, so nothing in it is under the LGPL:

- **No unibilium** (LGPL 3, reading terminal capabilities). Switched off
  with Neovim's own `ENABLE_UNIBILIUM=OFF`; mscribe's Neovim never draws to
  a terminal.
- **No xdiff** (libxdiff, LGPL 2.1, the diff behind diff mode and
  `vim.diff()`). `src/xdiff` is replaced by `xdiff/` here: a header with
  only the interface Neovim's own code uses, and an `xdl_diff()` that always
  fails, so `:diffthis` and `vim.diff()` report an error. mscribe's Review
  Changes has its own diff.
- **No gettext** (`ENABLE_LIBINTL=OFF`): messages are in English only, as
  in Neovim's own macOS release.
- **Version `v0.13.0-mscribe`**, shown by `:version`, `nvim --version` and
  the intro screen, as the Vim licence asks of a modified Vim.

Neovim is under the Apache 2.0 licence, with code from Vim under the Vim
licence (`assets/licenses/neovim-LICENSE.txt`). The files in `xdiff/` are
mscribe's own, under mscribe's licence.
