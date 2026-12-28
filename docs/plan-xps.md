# XPS: the plan

Status: **draft 3, 2026-12-28, after two red-team passes by three reviewers (§12); approved by the owner the same day.** It adds to `plan.md`, whose rules all hold:
bulletproof first, then the first frame, then accuracy; every control's rung is named.

## 1. What XPS is, and what is different this time

An XPS file is a zip of XML pages, fonts and pictures. Windows has printed to it since 2006. There are two dialects, which
differ in little more than names: Microsoft's own (`.xps`) and the standard, ECMA-388 (`.oxps`), which Windows 8 and later
write.

| Fact | What it means here |
|---|---|
| A page is a fixed list of things to draw | As in PDF, and unlike PostScript: any page can be opened by itself, nothing runs, the number of pages is known at once |
| The container is a zip, with layers of names above it | The new danger. Two readers can see two different documents in one file. Zip bombs |
| The content is XML | Entities, deep nesting, huge attributes. The shared `paranoid-xml` was written with this in mind |
| Its fonts are in the file | No stand-in fonts. But which glyph a letter is, half the files leave to the font's own table, as PDF does |
| Everything is drawn with a *brush*: a colour, a gradient, a picture, or another drawing | Every brush can be see-through. This is where our drawing code has to grow |
| Pictures: JPEG, PNG, TIFF, JPEG XR | We have decoders for three |

## 2. Decisions of the owner

Taken 2026-12-28, all as recommended.

| # | Question | Decision |
|---|---|---|
| D1 | How does a page reach the screen? | **One confined helper that draws XPS itself**, `mainsheet-xps-render`, speaking the protocol the viewer has. No PDF code is loaded, so your rule holds as it stands. The price is a painter for gradients, pictures and strokes beside PDF's, for the two follow different rules (§6). Going through PDF pages, as PostScript does, would need the same painter's work put into PDF's words, and a second process (§4) |
| D2 | JPEG XR, Microsoft's own picture format. We know of no decoder in Rust | Not in the first release. Its place is drawn as a grey box and the title names it. **How common it is we do not know**: 4 of the 190 ordinary sample files use it, all tests of it, but nearly all our samples are tests. Real documents (D7) decide whether a decoder is written |
| D3 | The standard wants a file that breaks its rules refused, and Microsoft's viewer does so; MuPDF shows nearly everything | **As strict as Microsoft wherever two readers could see two documents, or something hidden could show** (§5). The price: some real files will be refused that others open, and we cannot say how many, for we have hardly any real ones. All 190 ordinary samples pass. There is no "show it anyway": the title says why |
| D4 | Digital signatures: 36 files have some, 3 of them ordinary | Not checked. The title says **nothing**: anybody can put a signature part into a file, and "signed, not checked" would read as a badge. The README says that they are not checked |
| D5 | Printing instructions, thumbnails, the description of the text's structure | Ignored, but for the bookmarks, which stand in that description. A thumbnail in the file could show something else than the page, so ours is drawn from the page |
| D6 | When is the first release? | **After the outsider's review and the published attacks**, not before. For PostScript the review came after two releases, and what it found had to be mended in programs that were out. The release comes later for it |
| D7 | Real documents: can you supply some? | **Yes:** ten or twenty, printed from Windows, Office and a browser, as `.xps` and as `.oxps`. Of the ordinary samples only 10 are `.oxps`. They would stay on this machine. Without them the plan can be carried out, but D2 and D3 rest on tests written by Microsoft |

## 3. What does not exist (Eliminate)

- **Unpacking to disk.** A name in the zip is only a key to look up, so `../../` leads nowhere.
- **Anything outside the file.** A part named by an address, on the network or the disk, is not there; the helper could not
  open it if it wanted to.
- **Document types and entities.** `paranoid-xml` reports a `<!DOCTYPE`; our reader ends there. It never asks for entities, nor
  for any encoding but UTF-8 and UTF-16.
- **Encrypted entries**, compression other than "stored" and "deflate", archives in several files, packages in the package.
- **Print tickets, signatures, discard control, editing.** Not read.
- **System fonts.** A font that is not in the file is a missing font.

## 4. Architecture

```
mainsheet  →  mainsheet-xps  (viewer; trusted; links no parser)
                 │   the document as a sealed file, the framebuffer, and the frames of today
                 ▼
        mainsheet-xps-render  (confined, as the PDF helper is)
        zip → package → XML → drawing with mainsheet-raster
```

**What changes in the viewer and the protocol.** Little, but all formats share it, so the PDF and PostScript programs change
too:

| Change | Why |
|---|---|
| The words for a refusal name the format | Today every format's says "this is not a PDF file" |
| Refusals and failures get two more numbers: "the file says two things", "this page cannot be read" | Neither can be said today |
| The list of things left out gets "JPEG XR", "a missing picture", "a missing font", "a colour by profile" | It is a fixed list, and stays one |
| **A page that runs out of memory is asked for once more, of a fresh helper.** Only if that fails too is it the page's own fault, and remembered for this page and size. These replacements are counted apart from the three that a crashing helper gets, at most one for each page and size | Freed blocks are never joined again, so an innocent page can pay for what earlier ones took. By the code this holds for PDF today: it is tested there first, and mended first |
| The XPS helper gets a fixed heap | Today's is a share of what is free, and a file must show the same everywhere |
| `tools/check-structure` learns the new programs, and a new rule: the XPS helper links nothing whose name begins with `mainsheet-pdf` | "No PDF code is loaded" needs a control (Engineer) |

**Ways not taken**

| Way | Why not |
|---|---|
| Write each page as a PDF, as for PostScript | There it was needed: a program can be run only once, and must be kept apart from the drawing. Here it would add a process, a copy of every picture and font, and PDF's parser. PDF's gradients and tiles also follow other rules than XPS's (§6) |
| Teach the PDF helper XPS | Every PDF would carry the zip and XML code |
| An existing Rust crate for zip or XPS | None that refuses what §5 refuses. Reading a directory and two compression methods is little code |

**New crates**

| Crate | What | Faces the document |
|---|---|---|
| `mainsheet-zip` | Finds entries by name and unpacks them, within limits. EPUB will use it too | yes |
| `mainsheet-xps-syntax` | The package, the markup as a tree checked against the schema, values | yes |
| `mainsheet-xps-page` | Drawing a page: geometry, brushes, text | yes |
| `mainsheet-text` | Letters into words and lines, selecting, searching: the part of `reading.rs` and `finding.rs` that is not about PDF | letters and places |
| `mainsheet-xps-render`; the viewer `mainsheet-xps` | The two programs | the first |

**From the shared codecs:** `paranoid-xml`, `paranoid-png` and `paranoid-tiff` are pinned for the first time, each after a review
of its code. **They need one thing they do not have**: a picture's resolution. XPS places pictures by their size in inches, and
198 of the files have pictures that are not at 96 dots an inch. That is asked of the paranoid-codecs session (PNG's `pHYs`,
TIFF's resolution, JPEG's density; EXIF first), with a small reader of our own as the way out.

## 5. Reading the file

### The zip: one meaning (Eliminate)

Attacks on zip readers live where the format says a thing twice or leaves room. Every byte must be accounted for:

- **From the first byte to the directory, entry stands beside entry**, without a gap or an overlap. Then comes the directory,
  then, if there are, the two records of the 64-bit form, then the end record without a comment, and nothing after it.
- **The two headers of an entry agree** in name, flags, method, and in sizes and checksum where the first has them. Where they follow
  the data instead (25 ordinary files), only the layout counts that ends where the next entry begins.
- **A field of the short end record** is either its "see the long one" value or equal to the long one's.
- **The data is what was said**: size, checksum, and nothing left behind the end of the compressed stream.
- **Data whose size follows it** is found by its own end by readers who begin at the front. If the beginning of another entry
  stands within such data, it must be packed, and must end where the directory says.
- **Names** are plain ASCII without control characters, `\`, `;` (`unzip` takes `a;1` for `a`), or a segment that is empty or ends with
  a dot or a space. `%XX` stands for a byte outside ASCII or for a character that may not stand for itself, `%20` above all, and is
  the same as that; references in the pages are brought to one form too. No two names are equal but for capitals, and none is
  another's beginning (`a` and `a/b`). Entries for folders (71 ordinary files have them) must unpack to nothing, and are no parts.
- **What others go by**: an entry that needs a later version than 4.5 is refused, for others leave it out; and one whose attributes
  say it is a link, or a folder with a file's name.
- **Extra fields** may differ between the two headers. Allowed are the 64-bit sizes; times and owners (five kinds), which are not read; and
  Microsoft's padding, if it is nothing but zeros (50 ordinary files have it). One of each, and any other refuses the file, above all
  the one that gives an entry a second name.
- **What is said and not used** is fixed too: disk numbers 0, no flags but for "sizes follow", "UTF-8" and the compression's speed, no
  comments on entries.
- **Pieces** (`a/[0].piece`, `a/[1].last.piece`): numbered from 0 without a gap or a leading zero, one last, and no whole part of
  the same name. Names are compared after they are joined.

A reader written from these rules by the third reviewer opens all 190 ordinary files, once the padding is allowed. X1 tries them
again as built.

### The package: one document

- **Exactly one start part**, of either dialect. A file with one of each would show Microsoft's reader one document and a
  strict OpenXPS reader another; two files of the corpus do such a thing.
- The start is found by its **relationship**; documents and pages by the **`Source`** in the sequence and the document.
- A document or page that is listed twice is refused, for a small file could list a thousand million. At most 100,000 pages.
- `[Content_Types].xml` **is read**, for by it the standard tells what a part is, and whether a font is scrambled. Double entries,
  double relationship names and double resource keys are refused. Where type and first bytes disagree, the part is not used.
- **The dialect** is that of the start relationship. Every part that is read must be of the same, and of a choice only what is of the
  same is understood; what is ignored (print tickets, signatures) is not looked at.
- **Markup compatibility** (`AlternateContent`, `Ignorable`, `MustUnderstand`) is applied in one place, between the XML and
  everything else, so that no other code sees it. Understood are the names of the document's own dialect, of its
  resource keys, and those of the compatibility markup itself.

### What fails, and how much (D3)

| When | What | Costs |
|---|---|---|
| Opening | A fault in the directory, content types, root relationships, sequence or documents | The file: refused |
| Reading a page | A fault in its markup or dictionaries, or in the checksum of any part it uses; `MustUnderstand` of something unknown; **any value that cannot be read** | That page: a placeholder, and the others are shown |
| Reading a page | **Anything said twice**, or not as the standard's schema has it: `Fill` as an attribute and as an element, a dictionary with a source and content of its own, a required attribute missing, an element or a plain attribute the standard does not know. Two exceptions, written down, both in Microsoft's own samples: `Stretch` on a picture, and a `Resources` element with nothing in it | The same |
| Drawing a page | **The work or the memory runs out**; a mask or a brush cannot be made | The same. PDF shows such a page as far as it came; here what covers a sentence may come last |
| Drawing a page | A picture that fills a shape, or a font, is missing, of a kind we lack, or broken inside | A grey box, or empty boxes for letters, and a word in the title |

Pages are held to this because the picture *is* the document: if a white rectangle over a sentence is left out for a colour we
cannot read, we show what every other viewer hides. In the ordinary files nothing fails by it.

### Limits, all fixed numbers

| | Most | Largest seen in ordinary files |
|---|---|---|
| Entries of the zip; letters of a name | 262,144; 1,024. Names are compared where they lie, not copied | 1,147; some 100 |
| Pages | 100,000 | 299 |
| Unpacked: one part; a page's markup with its dictionaries | 128 MiB; 32 MiB | 5.5 MB; 3 MB |
| Elements in each other | 256 | 20 |
| Drawings in brushes in each other | 16 | 2 or 3 |
| Elements of a page; points of a figure | 1,000,000; 100,000 | 17,432; 5,002 |
| Stops of a gradient; resources; glyphs of an element | 4,096; 10,000; 5,000 | 129; 58; 255 |
| Coordinates | ±10^12; a page with a larger one fails | |

The standard's table 18-1 names the *least* a reader should manage, and real files go beyond it: Office writes gradients with 129
stops where the table has 100. Below the table are only the markup (64 MB there) and the number of pages (a million).

**Memory.** The heap is 2 GiB of address space, whatever is free; what is not touched costs nothing. Counted in blocks as the
allocator gives them, rounded up to powers of two:

| Share | MiB |
|---|---|
| Directory, content types, documents | 128 |
| One page's markup, elements, resources | 256 |
| Parts as they are unpacked, and what the decoders work with | 256 |
| Fonts and outlines, kept from page to page, emptied when full | 128 |
| Decoded pictures, the same; kept in their own samples and not blown up to colour, or decoded smaller | 256 |
| The page, its clips and coverage | 320 |
| Groups, masks, drawings in brushes | 512 |
| Kept free, for lists that grow and blocks that earlier pages left | 192 |

A group takes 40 MiB in a window of 4K, and the hungriest ordinary page needs six at once. A page that needs more than its share is
drawn in strips, each from the whole page and paid for as such; if that is too much work it is a placeholder.

**Work** is charged as everywhere, errors included. Opening has a budget of its own, as in PDF, and so has every question (a page's
size, a link, a selection). One read page is kept, so that ten questions about it read it once: a page is read whole when its size
is asked for, and there is one way of reading and not two. A link or bookmark that leads to a name is looked up in the documents' list of
names and leads to the top of its page, so that no other page has to be read for it.

## 6. Drawing

`mainsheet-raster` has the ground: exact coverage, both fill rules, groups, masks. **What XPS needs beyond it is new code**, and
PDF's own ways stay as they are, for they follow PDFium's habits and not this standard. A PDF page that changes by one dot is a
failure (Engineer).

**A brush is a function from a pixel to a colour and an opacity** (new, in raster). Gradients, pictures and drawings are three of
them. It is asked at the pixel's centre, so a brush that is tiled has no seams and does not drift, on a turned page too.

| XPS | What is built |
|---|---|
| Linear and radial gradients | Each pixel worked out, opacity apart from colour, in sRGB or linear light, the standard's rules for stops. Where circles overlap the *smallest* that holds the point counts: MuPDF and libgxps both have it wrong. Not PDF's painter, which reads a table of 256 colours at the pixel's corner. **A gradient is transformed with its shape**, as Microsoft draws it, and not measured on the page afterwards as §18.3.2 (8) has it: on `RenderTransforms` the two can be told apart at a glance |
| Pictures | Placed by their resolution; averaged where they are made smaller, smooth at any enlargement; tiled and mirrored in the brush |
| Drawings as brushes | Drawn once at the size needed, if that is not more than what shows; else straight onto the page. Every use costs something, shown or not |
| Edges | A path filled with any brush has the same edge as with a plain colour. PDF's habit of growing rectangles to whole pixels is not used, for here every picture is a filled path |
| Strokes | **No least width**: 31 files have lines thinner than a pixel, which PDF's rule would draw five times too heavy. Width 0 draws nothing. Miters are cut off and not turned into bevels. Three caps of four kinds: start, end, dash. Pieces that are not stroked |
| Figures without length | Dots, by the standard's rules |
| Groups | Anything with an opacity or mask is one shape: canvas, path with fill and stroke, a whole run of letters |
| Colours | sRGB, scRGB; a colour by ICC profile we cannot read is taken by its number of channels (1 grey, 3 RGB, 4 CMYK, more: the first four), as the standard says, and named in the title |

**Text.** Half the work is in the fonts:

- Which glyph a letter is, where `Indices` do not say (128 of the 168 ordinary files with text): the font's own tables, in the standard's
  order (table 9-8). Our reader keeps one Unicode table where fonts have two, and has to learn the order.
- Fonts in collections by number; OpenType with PostScript outlines (one file has some, found only when unscrambled); the measures
  for sideways and vertical text.
- Bold as the standard says it (1% of the size on each side, letters 2% further apart), and not as Microsoft's one picture of it
  looks, which is small and rounded to pixels. Slanted by 20 degrees.
- Clusters, right-to-left runs, sideways letters.

**Selecting and searching** use `UnicodeString`. That is what the file *claims* its letters are, as in PDF: a file can show one
number and give another to the clipboard. Letters without it cannot be selected.

**Links** go through the viewer's checks as today: `http`, `https`, `mailto`, and places in the document, by name or page number.

## 7. Accuracy: what is the truth?

Microsoft's own pictures exist for 47 of the sample files: 58 pages drawn at 96 dpi by the people who made the format.

| Reader | Agrees with Microsoft (coarse measure) | Reads `.oxps` |
|---|---|---|
| MuPDF 1.27 | 53 of 58, 3 more nearly | no: it takes the file for a book of comics and shows the pictures in it |
| libgxps | 40 of 58, 9 more nearly | yes |

1. **The standard comes first, and Microsoft's pictures say how it is meant.** Where they differ it is decided by hand and written
   down; the first entry is bold letters (§6).
2. **MuPDF is followed except where it is known to be wrong**, a list kept in the repository. It begins with: overlapping radial
   gradients, miters that turn back, lines of width 0, seams between tiles, sideways letters, the spacing of bold ones, radial
   gradients many repeats from their origin (`mb05`: a colour worked out by hand).
3. For `.oxps`, MuPDF is given the same file with the older dialect's names; libgxps is the second opinion.
4. **The measure is made in X0, before anything is judged by it.** That of PostScript gave MuPDF full marks on two pages where the
   difference can be seen (`Strokes`, `ImageBrush`). The new one must find MuPDF wrong on both and must pass a
   page against itself shifted by a hundredth of a pixel; then its numbers are fixed, and "like Microsoft" means passing it.
5. **Pages written from the standard**, with pixels worked out by hand, for what no picture shows: `.oxps`, profiles, scRGB, vertical
   measures, clusters, pictures at other resolutions, edges between pixels.

The corpus: 550 files with 1,492 pages, from Microsoft's sample sets, the conformance files of its driver kit (some 350 that each
break one rule), and the tests of eight projects. **It lacks ordinary documents**: nearly all of it was made to test something.
It is local only: Microsoft's licence allows testing on one's own computers and nothing else.

## 8. Proving it bulletproof

- All of `plan.md` §5 for the new process: confinement proof, red helper, panic list, attack classes, planted bugs.
- **A fixture for every rule in §5**, one file that breaks just that rule, and a plant that removes the rule.
- **The 350 files that break a rule**, each with the verdict we give it recorded, so that a change shows.
- **One page must not spoil the next**: ten hungry pages and then an ordinary one; and four that take their memory in blocks of four
  different sizes.
- **Attack classes**: zip bombs (deep, overlapping, many small parts), a part in a quarter of a million pieces, resources that use each other
  twice each, drawings in brushes in drawings, brushes of a million tiles, an attribute of 30 MB, a million empty elements,
  strokes with a million dashes, a page listed a million times.
- **The review that found the most for PostScript is planned, and before the release**: an outsider gets the code, a harness that
  measures time, units and memory, and the task to break the promises; for the container and memory at the end of X1, for the
  painter at the end of X3.
- **Fuzzing**: the zip reader, the path language, whole packages with markup put together from real elements.
- **Published attacks** on MuPDF's, libgxps' and Microsoft's readers, as for PostScript.

## 9. First frame

Target: a simple page within 25 ms by `tools/ttff-check`, where a PDF takes 20.2 and an EPS 22.5. One process, as for PDF; to read are the directory, four small XML parts, the page and its fonts. Those are
unpacked whole: 112 KB in the median, 5.5 MB at most in the corpus. That costs 0.3 ms in the median and
3.5 ms at most (601 fonts, X0), and nine pages in ten need less than 450 KB of fonts: nothing is built to avoid it.

## 10. Milestones

| | Milestone | Done when |
|---|---|---|
| X0 | What could sink it | The measure of §7. A throwaway reader passes it on Microsoft's pictures of `Mitered`, `XPS_in_strokes`, `Shape`, `Strokes`, `RadialGradientBrush`, `ImageBrush`, `IsSideWays_and_BidiLevel`, and one picture that is not at 96 dpi. The three codecs reviewed, and the resolution settled. A font's cost measured. A page that runs out of memory is asked for again, for PDF first. **Done 2026-12-28** (below) |
| X1 | The container | Zip, package, schema, markup compatibility; every conformance file has a verdict; attack classes; fuzzed; **reviewed by an outsider** |
| X2 | Pages on the screen | Paths, strokes, plain colours, clips, transforms, text with everything fonts need for it; viewer, protocol, dispatcher |
| X3 | Brushes | The new painter; gradients, pictures, drawings, opacity and masks. The outsider's second review, published attacks, desktop entry. **The first release** |
| X4 | Reading | The text module moved with no PDF page or selection changed; links, bookmarks, selecting, searching; thumbnails |
| X5 | Accuracy | The corpus and the owner's documents judged; JPEG XR decided; first frame |

**What X0 found.** The rules of §6, written down in a throwaway reader of some 500 lines, agree with Microsoft on **54 of 58 pages**
by the new measure, where MuPDF agrees on 42 and libgxps on 38; all seven files named are among them. The four that are left:
small letters, which Microsoft draws heavier (3), and one row of pixels where a gradient starts again (1). Pictures at 72, 75, 150,
200, 220, 300, 600 and 1200 dpi come out as in MuPDF or libgxps with their stated resolution, and nearly all differ without it.
paranoid-xml was read and no fault found; -png and -tiff are read at the commit that brings the resolution, which their project has
promised. A document of small strings did spoil the next page of a PDF; that is mended and released (d5500c0).

**X1 as built (2026-12-28), and reviewed the same day** by an outsider with a harness and the task to break its promises: 13 findings
of weight, all proved by running and all mended (a page in the wrong colour by dictionaries within dictionaries; 1 GB of memory and 21
seconds from 1.5 KB; two ways to hide a second document from us and not from others). No program used the code yet. `mainsheet-zip` and `mainsheet-xps-syntax`. Each rule of §5 has a file in the tests that breaks it alone.
Of the 550 files, all 190 ordinary ones open, and one page fails, which says it must be understood and is not (`MustUnderstand`).
On the others the verdicts are those of the third reviewer's reader, or stricter where it only took notes. In the worst documents
that were thought of, a unit of work costs 0.1 to 0.9 ns, and no page of 32 MB takes half a second to read. Mutation testing found
what the first tests did not reach: allowed flags, single values, part types; they do now.

**X2 and most of X3 as built (2026-12-28).** `mainsheet-xps-page`, `mainsheet-xps-render` and the viewer `mainsheet-xps`; in the
painter the strokes of §18.6, brushes, exact clips. Of 227 pages of ordinary files that need no picture 216 come out as MuPDF or libgxps draw
them, and the other 11 were looked at one by one: hinted letters, which Mainsheet never has, and edges. The first real files taught what
no test file did: an Office document has a thousand masks on a page, each no larger than what it covers.

**The rest of X3 as built (2026-12-28).** Pictures: JPEG, PNG and TIFF, which must be what the package says they are; resolution by EXIF,
then JFIF, `pHYs` or TIFF's tags; the profile beside a picture before the one within, if it is of the kind we read (matrix and curves), else
the colours as they are and a word in the title; ink by the table PDF uses. A JPEG is decoded no larger than it is shown. Pictures have an
allowance of work apart, 2^31 units, for one ordinary page has 21 megapixels of small ones. Those that stand upright are painted a row at
a time, at 40 ns a pixel instead of 250. **54 of Microsoft's 58 pages are like Microsoft's**, the same as the throwaway reader's; of 357
pages of ordinary files 313 are like MuPDF or libgxps. A file of 96 pictures in every format, each beside a screenshot of how it should
look, has one that differs: Huffman data that its author calls special. (TIFFs of ink with an opacity were three more, until the
decoder gave it.) MuPDF puts a grey profile on samples already multiplied by their opacity, and is wrong on the same file.

**X4 as built (2026-12-28).** `mainsheet-text` holds what makes words and lines of letters, and what a helper remembers to answer about
them; it was taken out of the PDF crates with their tests unchanged. An XPS page is gone through once for its letters and its links: letters
stand where they are drawn, a cluster shares its glyphs' width, and drawings within brushes are left out. Of links over each other the topmost
counts (M9.2). Names are looked up in the lists of the documents (M9.5) and page numbers count all documents (M9.8), so no page is read to find
another; a link leads to the top of its page. A name that is known counts though the folder before it is wrong, as MuPDF has it. Of the 300
links in the samples 299 lead somewhere; the last names a picture that is not there. Bookmarks that cannot be read are none: no page hangs
on them. The reading order that a document may state (StoryFragments) is not used: the order of the markup is.

**X5 so far (2026-12-28), without the owner's documents.** `corpus/xps.tsv` names the 550 files, `docs/accuracy/xps.txt` what becomes of each and
how 357 pages compare with two readers. The 44 pages that are like neither were looked at one by one. That found a fault of ours: a picture
squeezed one way was blurred the other way too, for it was halved by the stronger of the two. Now it is halved by the weaker, and averaged
across and down by as much as each needs.

First page, from the command to a finished image at 96 dpi, for the 190 ordinary files: 16 ms in the middle, 41 for three of four, 62 for
nine of ten, 248 at worst (it was 17, 47, 76 and 296). A path that is filled, stroked and half opaque has a layer as large as itself and not
as the page; a drawing that is shown once is drawn in its place and not as a picture first, which is sharper too; pictures without an opacity
no longer pay for one. What is left at the far end is decoding: 20 megapixels on one page.

Gradients (2026-12-28) take 18 to 43 ns a pixel where they took 38 to 117, and are the same to the last bit, or to a rounding where two bytes are
equally near: what holds for the whole gradient is worked out once, each pixel begins at the stops of the one before it, and linear light is
turned into bytes by the 255 values at which the byte changes, not by powers. Pages with large ones are a fifth to a quarter faster. A shortcut
for turned pictures was tried and brought nothing. **Colours of drawings by a matrix profile are not built**: of the 550 files 13 name a profile for
one, and each of those is a printer's, made of tables. The owner's documents may show another picture.

**What is an XPS file** to the dispatcher: a zip (`PK\3\4` at the start) goes to the XPS viewer, which looks inside and says "this
is not an XPS file" to any other. EPUB will be told apart by the `mimetype` it begins with. `%PDF-` in the first KiB still means PDF,
and the XPS viewer refuses such a file too, so that no file is two things.

## 11. Survey (2026-12-28)

| Question | Answer |
|---|---|
| Which files? | 550 different ones; 190 of them, some 1,140 pages, are zips not made to break a rule ("ordinary" here) |
| How large? | Median 104 KB, largest 37 MB; a page's markup 8 KB in the median, 134 KB for one in ten, 3 MB at most |
| How packed? | "Stored" and deflate but for one broken on purpose; best ratio 75 to 1; 8 in pieces, 8 in the 64-bit form |
| Which text encodings? | UTF-16 in 2,396 parts, UTF-8 in 4,044. Both are ordinary |
| Which pictures? (of the ordinary) | JPEG 83 files, PNG 68, TIFF 21, JPEG XR 4 |
| Which brushes? (of the ordinary) | Pictures 88, linear gradients 45, visual 26, radial 20, opacity masks 19 |
| Which fonts? | Scrambled in 478 files, plain TrueType in 47 |

## 12. Red-team record

**Pass 1, 2026-12-28**, on draft 1, by two reviewers who saw only the draft, the code, the standard and the files: one as an author
of hostile files, one looking for wrong pages and for costs not admitted. 7 blockers and 23 larger findings. D1 held with both;
nearly everything else changed.

| Finding | Now |
|---|---|
| **Blocker.** The zip rules refused 8 real files, and left a dozen other double meanings open | §5, every byte accounted for |
| **Blocker.** Two documents could be in one file above the zip; pages were to be found the wrong way | §5, the package |
| **Blocker, both.** "The viewer does not change" | §4, the list |
| **Blocker.** The memory limits did not fit the memory there is, and one page could starve all after it | §5 shares; helpers replaced |
| **Blocker.** Pictures are placed by a resolution that our decoders do not tell | §4, X0 |
| **Blocker.** "Gradients move from PDF's code" cannot work: other rules | §6, a painter of its own |
| "Lenient where only the picture is at stake" would show what others hide | §5, what fails |
| "Signed, not checked" is a badge for whoever wants one | D4 |
| "Text is glyphs by number", "exact, and not guessed" | §6 |
| Thin lines, miters, caps, edges of pictures, tiles that drift, groups | §6, each with what is built |
| "Colours with a plain one beside them" do not exist | §6 |
| Bookmarks were promised and their part ignored | D5 |
| The accuracy measure could not see visible differences; both readers are wrong in places | §7 |
| Budgets for opening and for questions; costs of gradients and nested drawings | §5, §6 |
| X0 would have passed without meeting any of this | §10 |

**Pass 2, 2026-12-28**, on draft 2, by a third reviewer, who wrote a reader from the rules of §5 and ran it over all 550 files, and
judged whether pass 1 had been answered or only reworded. 15 findings, 3 of them blockers. All changed the plan.

| Finding | Now |
|---|---|
| **Blocker.** The new zip rules refused 50 of 190 ordinary files, for a padding field Microsoft writes | §5; with it allowed, all 190 open |
| **Blocker.** The standard's least was taken for our most: 27 ordinary pages failed | §5, limits with what was seen beside them |
| **Blocker.** Replacing a hungry helper used up the three restarts, and punished the wrong page | §4: asked again, counted apart |
| The memory shares left nothing for the page itself | §5, a new table with a reserve, and strips |
| A page that stops halfway may show what comes to be covered | §5: a placeholder |
| Double meanings inside a page | §5, the schema |
| The release came before the review | D6, §10 |
| The goals for accuracy and speed could not be missed | §7, the measure first; §9, a number |
| Names outside ASCII were refused | §5 |
| D1 to D3 hid their price; real documents were not asked for | D1 to D3, D7 |
| Two ways of reading a page; links that read other pages; scans blown up in memory | §5 |

With these changes its reader finds no ordinary file refused, and no ordinary page failed for a value that cannot be read.
