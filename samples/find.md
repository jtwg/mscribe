# Find test page

Open this in **Split** view (⌘2), press ⌘F, and try the searches below.
Both panes should always move to the same place.

## Matches on both sides

The word apple appears here, and apple again here.

## Only in the rendered text

Search for `quick brown`: in the source the words are split by markup.

The **quick** brown fox. The *quick* brown dog.

Search for `Tom & Jerry`: the source writes the ampersand as an entity.

Tom &amp; Jerry

## Only in the source

Search for `example.org`: it's in a link's address, which isn't shown.

Read the [project page](https://example.org/mscribe) for details.

Search for `**`: emphasis markers are only in the source.

## Options

- **Aa** (Match Case): `Apple` finds one match, not three. Apple.
- **ab** (Whole Word): `cat` finds cat but not concat or cats.
- **.\*** (Regular Expression): `^## ` finds every second-level heading
  in the source; `colou?r` finds color and colour.

## Far down the page

Padding so scrolling is visible.

1. one
2. two
3. three
4. four
5. five
6. six
7. seven
8. eight
9. nine
10. ten

The last apple is down here.
