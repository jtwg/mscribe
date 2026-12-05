# Vendored dependencies

## gpui-base 0.12.0 (patched)

A copy of [gpui-base](https://crates.io/crates/gpui-base) 0.12.0, part of
[GPUI Kit](https://gpui-kit.com), licensed under the Apache License 2.0
(`gpui-base/LICENSE-APACHE`). `Cargo.toml` uses it in place of the published
crate through `[patch.crates-io]`.

**Why:** gpui-base 0.12.0 knows two things mscribe needs but doesn't expose
them: where each part of the document is in the preview (for Split view's
scroll sync), and a way to scroll the editor to a position without moving
the selection (for Vim's Visual mode).

**What changed** (marked "mscribe patch" in the code):

- `src/text/document.rs`: when the preview doesn't scroll itself, each
  top-level block is wrapped in a full-width element that records its bounds
  as it's laid out.
- `src/text/state.rs`: `TextViewState::block_layout()` returns each top-level
  block's source range and its last laid-out bounds.
- `src/input/base/state.rs`: `reveal_offset()` scrolls the editor to show a
  position without moving the cursor or selection, which Vim's Visual mode
  needs (selecting scrolls to the selection's fixed end, not the moving one).

Nothing else differs from the published crate. To see the exact changes:

```sh
diff -ru ~/.cargo/registry/src/*/gpui-base-0.12.0 vendor/gpui-base
```

**Upgrading GPUI Kit:** re-apply these changes to the new gpui-base version
(or drop this copy if GPUI Kit has added an equivalent API), then run
`cargo test` in `vendor/gpui-base` and in mscribe.
