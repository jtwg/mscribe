# Vendored dependencies

## gpui-base 0.12.0 (patched)

A copy of [gpui-base](https://crates.io/crates/gpui-base) 0.12.0, part of
[GPUI Kit](https://gpui-kit.com), licensed under the Apache License 2.0
(`gpui-base/LICENSE-APACHE`). `Cargo.toml` uses it in place of the published
crate through `[patch.crates-io]`.

**Why:** gpui-base 0.12.0 knows two things mscribe needs but doesn't expose
them: where each part of the document is in the preview (for Split view's
scroll sync), and a way to scroll the editor to a position without moving
the selection (for Vim's Visual mode). It also lets an app take the editor's
text input (for Vim's typing, input methods included). It also carries one bug fix in the
editor's line wrapping, and lets preview highlights recolour their text.

**What changed** (marked "mscribe patch" in the code):

- `src/text/document.rs`: when the preview doesn't scroll itself, each
  top-level block is wrapped in a full-width element that records its bounds
  as it's laid out.
- `src/text/state.rs`: `TextViewState::block_layout()` returns each top-level
  block's source range and its last laid-out bounds.
- `src/input/base/state.rs`: `reveal_offset()` scrolls the editor to show a
  position without moving the cursor or selection, which Vim's Visual mode
  needs (selecting scrolls to the selection's fixed end, not the moving one).
- `src/input/base/state.rs`: `set_text_input_hook()` sends the editor's text
  input from macOS (typing, an input method's composed and committed text, a
  dead key, press-and-hold accents) to the app instead of into the text, even
  while the editor is read-only; `hooked_marked_text()` is what's still being
  composed, which the editor reports as marked text at the cursor without
  showing it. Vim mode uses it, so input methods type into Neovim. The app's
  own edits (`insert`, `replace` and the like, through `with_edits_allowed`)
  still go into the text. Tested by `input_methods_type_into_vim`.
- `src/input/editor/display_map/text_wrapper.rs`: a bug fix. An editor that
  had never been laid out (a Markdown document in the Read view) could be
  given soft-wrap rows for its text anyway, at zero width, when settings
  were applied. Replacing that text kept the rows, and the first layout of
  a shorter text crashed reading past its end (opening a TOML file from the
  Read view did it). Now nothing is wrapped before the first layout: font,
  width, tab size, indent and inline-size changes are stored, and the first
  layout wraps once with them (this also saves rewrapping hidden documents,
  a line per character, on every settings change). Replacing the text before
  that layout drops any rows anyway, and the first layout wraps from scratch.
  Tested by `new_text_in_an_editor_never_shown_lays_out`.
- `src/text/range_highlight.rs`, `src/text/inline.rs`, `src/text/inline_flow.rs`,
  `src/text/node.rs`:
  range highlights in the preview can set a text colour as well as a
  background (`RangeHighlight::with_foreground`), so Find can invert its
  current match, which a background alone can't make readable in every
  theme. Each highlight's per-leaf entry becomes a `RangePaint` (background,
  optional text colour) on the paths that already carry the backgrounds;
  before layout, `Inline` layers the text colours over its marks with the
  crate's own `foreground_highlights`, as an editor host's are, the way
  link hover recolours a link. Backgrounds paint as before. Tested by
  `preview_recolour_tests` (in `src/app/find.rs`) through
  `test_support::range_highlight_text_runs`, which runs the same recolour
  step as layout (`range_foreground_highlights`) and exists only with the
  `test-support` feature.
- `src/text/inline.rs` also draws the preview's selection inverted the
  same way: the selected text laid out in its `mark_text` colour (the
  recolour step, `layout_paints`, with highlights after it so they win) on
  the same fill, with range highlights painted again over that fill. Tested by
  `a_faint_selection_keeps_the_text_colour_and_a_highlight_wins_over_it`.
- `src/input/mod.rs`, `src/input/base/state.rs`, `src/input/base/element.rs`:
  every input (the document editor and text fields such as the find field)
  draws its selection inverted, visible in any theme where a theme's
  selection colour behind unchanged text could be too faint to see: a
  fill `SELECTION_STRENGTH` (33%) of the way from the background to the
  text colour (`selection_fill`), with the text in whichever of the two
  colours stands out more on it (`mark_text`); both in `input/mod.rs`,
  shared with the preview and mscribe. `InputBaseState::inverted_selection` is that as a text
  decoration, only while the input has the keyboard in the active window and
  isn't masked; `highlight_lines` composes it after the app's decorations,
  so Find's stronger marks win where they overlap. The selection's outline
  (which also covers line ends) is painted in the same fill before the text
  backgrounds rather than after them, so it doesn't hide the match blocks. Tested by
  `a_selection_in_the_focused_editor_is_inverted`.
- `src/text/mod.rs`, `src/test_support.rs`: test-only (`test-support`
  feature) access to that recolour step, `range_highlight_text_runs`, for
  the tests above. Not compiled into the app.

Nothing else differs from the published crate. To see the exact changes:

```sh
diff -ru ~/.cargo/registry/src/*/gpui-base-0.12.0 vendor/gpui-base
```

**Checked:** `vendor/gpui-base.sha256` lists a SHA-256 hash for every file
here, and a test (`src/vendor_check.rs`) fails if any file differs, appears or
disappears, since Cargo doesn't checksum a local `[patch]` copy. After a
deliberate change, run `scripts/vendor-manifest.sh`: it regenerates the list
and shows which files differ from the published crate (only the ones above
should).

The check catches accidental edits. A deliberate change comes with a
regenerated `vendor/gpui-base.sha256`, so the safeguard for those is review:
any change to that file needs the full `diff -ru` against the published crate.

**Upgrading GPUI Kit:** re-apply these changes to the new gpui-base version
(or drop this copy if GPUI Kit has added an equivalent API), run
`scripts/vendor-manifest.sh`, then run `cargo test` in `vendor/gpui-base` and
in mscribe.
