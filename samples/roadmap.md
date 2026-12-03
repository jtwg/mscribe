# mscribe roadmap

Living notes for the first release. Everything here is a plan, not a promise. See the [GPUI Kit docs](https://gpui-kit.com) for the toolkit, and *try resizing the window* to watch the table below.

## Feature matrix

| Feature | Problem it fixes | Layouts | Vim | Shortcut | Milestone | Status | Notes |
|---|---|---|---|---|---|---|---|
| Open any folder | Vault apps make you keep notes in one special folder | Sidebar | — | ⇧⌘O | M1 | Planned | Add as many folders as you like; sub-folders are scanned for .md files |
| Adjustable reading width | Fixed-width viewers squeeze wide tables | Read, Split | — | ⌘= / ⌘− | M1 | Planned | Readable, Wide or Full; anything still too wide scrolls sideways |
| Pop-out blocks | Big tables are hard to read in place | Read, Split | — | ⌥⌘P | M2 | Planned | Opens a table, code block or image in its own resizable window |
| Side-by-side preview | Switching back and forth to check formatting | Split | `:vsplit` | ⌘\ | M1 | Planned | Draggable divider; preview follows the cursor |
| Edit / Read toggle | Not everyone wants two panes | Edit, Read | — | ⌘E | M1 | Planned | Keeps your place when you switch |
| Vim mode | Mouse-heavy editing and navigation | All | Normal, Insert, Visual | ⌥⌘V | M2 | Exploring | `Ctrl-W` splits, `/` to search, `n` and `N` for next match |

## Open questions

- Should pop-out windows stay in sync while you edit?
- Which Vim motions matter most for prose: `gj`/`gk`, `(` and `)`?
- Per-folder settings, or one global config?

> Themes come from macOS Terminal profiles. Use the theme button in the toolbar to cycle through them.

```rust
fn main() {
    println!("code blocks get syntax colors too");
}
```

**Bold text**, _italic text_, and `inline code` round out the sample.
