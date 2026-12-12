# Themes and settings

Choose **mscribe → Settings…** (⌘,). Settings has three tabs.

## Text

- **Reading font** for the rendered page, and **Fixed-width font** for code and the
  editor. **Show all fonts** lists every font on your Mac, not just the suggestions.
- **Text size.** **Format → Font → Actual Size** (⌘0) comes back to it.
- **Reading line height** and **Editor line height**.

A sample shows the result as you change them.

## Appearance

- **Theme:** **Match System** follows your Mac's light or dark appearance, or choose
  **Light** or **Dark** always. Imported themes are listed here too.
- **Import Terminal Theme…** takes colors from a macOS Terminal theme (a `.terminal`
  file). Text, headings, links and code are colored from its palette.
- **Brighten dim theme text** makes a theme's text easier to read if it's too faint.
- **Remove** deletes an imported theme.

To get a Terminal theme:

- **From Terminal:** choose **Terminal → Settings → Profiles**, select a profile, then
  click **⋯** below the list and choose **Export…**.
- **Online:** many people share Terminal themes as `.terminal` files.

mscribe only reads the colors from a theme file. A `.terminal` file can also contain a
command that Terminal runs when you open the file, so don't open downloaded theme files
in Terminal unless you trust them. Importing them into mscribe is safe.

## Editor

- **Show line numbers** and **Wrap long lines** in the editor.
- **Vim:** **Use Vim keys in the editor**, and its options. See [Vim mode](Vim%20mode.md).

## Starting over

**Reset mscribe…**, at the bottom of Settings, returns every setting to its default.
Every window closes, and the sidebar's folders and Vim history are forgotten. Imported
themes are kept, and your files aren't changed.
