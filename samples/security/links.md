# Link safety test

Hover over each link to see where it really goes, then click it.

## Should open without asking

- [A web page](https://mscribe.dev)
- [An image](ok.png)

## Should ask first, showing the real target

- [A Word document](report.docx): asks, then opens in its default app.
- [A spreadsheet](data.csv): asks, because spreadsheet apps can run formulas.
- [A network share](smb://example.invalid/share): asks before handing it to Finder.
- [System Settings](x-apple.systempreferences:com.apple.preference.security): asks first.

## Should never run: Show in Finder only

- [Setup guide](setup.command): a script disguised as a guide.
- [Terminal](/System/Applications/Utilities/Terminal.app): an app, by absolute path.
- [Calculator](FILE:///System/Applications/Calculator.app): an upper-case `FILE:` URL.
- [A folder](a%20folder)
- [User guide (PDF)](guide.pdf): looks like a PDF, but it's a symlink to `setup.command`.
  The dialog should say what it really is.
- [Report](%E2%80%AEfdp.command): its name contains an invisible character that makes
  `fdp.command` display backwards as a PDF. The tooltip and dialog should show `<U+202E>`.
  Run `samples/security/make-tricky-files.sh` first to create the file (it isn't committed).

## Images

Allowed, inside this folder:

![swatch](ok.png)

Blocked, outside your sidebar folders (should show nothing):

![outside](/System/Library/CoreServices/CoreTypes.bundle/Contents/Resources/AlertStopIcon.icns)
