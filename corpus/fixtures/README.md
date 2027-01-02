# Hand-written fixtures

Tiny documents written by hand for Mainsheet (MIT, like the rest of the repository): plain text with
an exact cross-reference table, pure vector content, so both oracles agree on them.
`tools/oracle-render --self-test` renders them to prove the oracle container works.

- `vector-shapes.pdf`: one 200×100 pt page, a red filled rectangle and a blue 4 pt stroke.
- `links.pdf`: three links on the first of two pages, for `tools/window-check`: an address, a named place on
  the second page, and a program to start; and an outline that leads to the same.
- `words.pdf`: two pages with a few words in Courier, whose letters are 12 points wide there, for
  `tools/window-check` to select and to find.
- `layers.pdf`: two pages 200 points square; on the first a red and a blue square in one place, of which one at a
  time shows, a note and a locked frame, each a layer, for `tools/window-check` and the helper's tests.
- `two-page-sizes.pdf`: a Letter page with a stroked frame, then a 300×200 pt green page.

- `page.xps`: one page of 400 by 300 units (300×225 pt) with a filled shape, a stroked one, a gradient and a PNG of 16 by 16
  pixels; its parts are stored as they are, so it can be read in an editor. For the dispatcher, the first frame and the
  installer.
- `reading.epub`: a book of three chapters with 1, 2 and 1 pages; on the first page a quarter of it each that leads to an address,
  one that leads to the second page of the second chapter, nothing, and two words; its contents have four entries.
- `packed-by-hand.epub`: the same book as somebody packs it who knows nothing of `mimetype`: that is the last part, and packed. For the
  dispatcher's test.
- `reading.xps`: two pages of 400 by 400 units; on the first a band that leads to an address, one that leads to the second
  page, and two words; on the second two more, and bookmarks to both, for `tools/window-check`. Its font is not in it: what a
  page says does not hang on that.

The accuracy corpus itself is not committed: `corpus/manifest.tsv` names each file by sha256 and
`tools/corpus-fetch` downloads it into `.cache/corpus/`.
