# Vim mode

Vim mode is off unless you turn it on: **Settings → Editor → Use Vim keys in the
editor**. It's real Vim. mscribe runs its own copy of Neovim behind the editor and sends
it your keys, so motions, operators, text objects, counts, `.`, macros, registers,
marks, Visual, Visual Line and Visual Block modes, `:s`, `:g`, `:normal` and the rest
work as they do in Vim. It doesn't use a Vim or Neovim you have installed, or your
configuration.

The status bar shows the mode (NORMAL, INSERT, VISUAL and so on). While a command waits
for more keys, the keys typed so far show at its right.

## How it fits into mscribe

- **Saving and closing** are mscribe's: `:w` saves the document, `:q` closes its tab
  (asking about unsaved changes), and `:wq`, `:x`, `ZZ` and `ZQ` do what you'd expect.
  `:w other.md` is refused, and `:e` and `gf` don't open other files.
- **Links:** `gx` opens the link under the cursor as clicking it does, by the same
  rules: apps and scripts are only shown in Finder, and links that hand off to other
  apps ask first.
- **Windows:** Ctrl-W `h`, `l` and `w` move between the sides of a split window, and
  Ctrl-W `v` or `:vsplit` splits it. mscribe splits side by side only, so Ctrl-W `s`
  and `:split` say so.
- **Undo:** `u`, Ctrl-R and ⌘Z undo and redo whole Vim changes.
- **Scrolling:** `zz`, `zt`, `zb`, Ctrl-E, Ctrl-Y and paging move the view, and `H`,
  `M` and `L` go to what's on screen.
- **The mouse:** click to move the cursor. Drag to select, and the selection is Visual
  mode's: the next key acts on it.
- **Typing:** input methods, dead keys (such as ⌥E then E for é) and press-and-hold
  accents work in Insert mode and on the command line.
- **History:** `:` and `/` keep their history between launches, unless you turn off
  **Remember : and / history between launches** in Settings.
- **Tabs** are 2 columns wide, and the Tab key types spaces. Ctrl-V Tab types a tab.

## The clipboard

Yanks, deletes and puts use the Mac's clipboard, so you can yank in mscribe and paste
in another app, or copy in another app and put with `p`. `"+` and `"*` always use the
clipboard. ⌘C copies a Visual selection, and ⌘V pastes.

To keep plain yanks, deletes and puts inside Vim, turn off **Yank, delete and put use
the clipboard** in Settings.

### If macOS asks about pasting

macOS may ask **"mscribe is trying to access the pasteboard"** when you put with `p`
something you copied in another app. Because `p` isn't the Mac's own Paste command,
macOS checks with you first. ⌘V never asks.

- Click **Allow Paste** to put it. mscribe asks again only when something new has been
  copied, not for every `p`.
- **To stop being asked:** open **System Settings → Privacy & Security → Paste from
  Other Apps**, and set the menu next to mscribe to **Allow**. (**Ask** is the usual
  question each time; **Deny** never lets `p` put what other apps copied.) mscribe
  appears there once macOS has asked you the first time. Quit and reopen mscribe for
  the change to apply.

## Reading with Vim keys

In Read view, or the rendered side of Split view, Vim keys read rather than edit, as in
`less`. The status bar shows **READ**.

| Keys | Do |
|---|---|
| `j` `k`, Ctrl-E Ctrl-Y | Scroll a line |
| Ctrl-D Ctrl-U | Scroll half a page |
| Ctrl-F Ctrl-B, Space | Scroll a page |
| `gg` `G` | Go to the top or bottom |
| `/`, then `n` `N` | Find, then step through matches |
| `i` | Switch to Edit view, typing where you were reading |

## Not included

A `vimrc` or `init.lua`, plugins, `:help`, diff mode, `:terminal`, and Neovim's own
windows and tabs.

Like any Vim, it can run shell commands you type (`:!`) and read files (`:r`), with
mscribe's access to your files.
