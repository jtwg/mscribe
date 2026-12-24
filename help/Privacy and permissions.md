# Privacy and permissions

mscribe doesn't collect any information about you or what you write. It has no
accounts, analytics or ads.

## Your files

- **mscribe opens only what you choose:** the folders you add to the sidebar and the
  files you open. In the Mac App Store version, macOS enforces this: mscribe can't
  reach anything else.
- **It changes your files only when you ask it to:** saving, renaming, moving, trashing.
- **Removing a folder from the sidebar** also gives up mscribe's access to it.

## Images and links

- **Images from the web aren't loaded.** A web image lets whoever sent the document
  see when, and from where, it's read. Images in the document's folder and the
  sidebar's folders show as usual.
- **Links** to web pages open in your browser only when you click them. Links that
  could run something (apps, scripts, installers) are only shown in Finder, and links
  that hand off to another app ask first.

## Tips

mscribe is free. In the Mac App Store version, **mscribe → Leave a Tip…** lets you
support it if you'd like to. Tips are optional and don't unlock anything, and mscribe
never asks for one. The App Store handles the payment: mscribe learns only whether it
went through, not who you are or how you paid.

## When macOS asks

- **"mscribe is trying to access the pasteboard."** In Vim mode, putting something
  you copied in another app with `p` can make macOS ask first. See
  [Vim mode](Vim%20mode.md#if-macos-asks-about-pasting) for why, and how to allow it
  once and for all in **System Settings → Privacy & Security → Paste from Other Apps**.
  ⌘V never asks.
- **Opening a folder or file** from somewhere new goes through macOS's Open dialog, which
  is how you give mscribe access to it.

## Vim mode

The Neovim inside mscribe uses no configuration or plugins, and nothing in a document
can make it run anything. Shell commands you type yourself (such as `:!`) do run, with
mscribe's access to your files.
