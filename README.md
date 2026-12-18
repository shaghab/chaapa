# Chaapa

A lightweight Word-style word processor for Windows that opens and saves
`.docx` files. It covers the 20% of Word that people use 80% of the time.

Built with **Rust** ([Tauri 2](https://tauri.app)). The window uses the
Windows WebView2 runtime, so the app is small (about 10 MB) and starts fast.

## Features

| Area | What you get |
| --- | --- |
| **File** | New, Open (.docx), Save, Save As, Print / Save as PDF, double-click a .docx in Explorer to open it, drag a .docx onto the window, "Save changes?" prompt on close |
| **Font** | Font family, size, grow/shrink, **bold**, *italic*, underline, strikethrough, subscript, superscript, font colour, highlight, clear formatting |
| **Paragraph** | Bullets, numbering, nested lists (Tab / Shift+Tab), indent, align left/center/right/justify, line spacing, space before/after |
| **Styles** | Normal, Heading 1–4 (Heading 5–6 are read from files too; Title opens as Heading 1) |
| **Insert** | Tables (grid picker), pictures (button, paste, or drag and drop), links, page breaks, horizontal lines, today's date, text boxes, comments |
| **Header & Footer** | Double-click the top or bottom of a page (or Insert → Header / Footer / Page Number): page numbers, "Page X of Y", pictures, Different First Page, Different Odd & Even Pages |
| **Review** | Footnotes and endnotes, comments in a pane beside the page, Track Changes (insertions and deletions, with author and time), Accept / Reject one or all, Previous / Next |
| **Picture** | Wrap Text: In Line, Square, Top and Bottom, Behind, In Front; position left / center / right. EMF and WMF pictures are shown and saved back unchanged |
| **Table** | Insert/delete rows and columns, merge and split cells, header row, keep row together, cell shading, column resize |
| **Layout** | Margins (Normal/Narrow/Moderate/Wide), Portrait/Landscape, Letter/A4/Legal/A5/Executive, each for the section the cursor is in; section breaks (Next Page, Continuous); one, two or three columns |
| **View** | Print Layout with real pages: long paragraphs and tables continue on the next page, with widow/orphan control and room for footnotes; zoom (Ctrl+wheel, slider), page width |
| **Editing** | Undo/redo, Find & Replace (match case), spell check, word count, "Page X of Y" |

### Keyboard shortcuts (same as Word)

`Ctrl+N` new · `Ctrl+O` open · `Ctrl+S` save · `F12` save as · `Ctrl+P` print ·
`Ctrl+Z / Ctrl+Y` undo/redo · `Ctrl+B / I / U` · `Ctrl+=` subscript ·
`Ctrl+Shift+=` superscript · `Ctrl+] / Ctrl+[` font size · `Ctrl+L / E / R / J` align ·
`Ctrl+1 / 2 / 5` line spacing · `Ctrl+Alt+1..4` headings · `Ctrl+Shift+N` Normal ·
`Ctrl+Space` clear formatting · `Ctrl+K` link · `Ctrl+Enter` page break ·
`Ctrl+F` find · `Ctrl+H` replace · `Ctrl+Click` open a link ·
`Ctrl+Alt+M` comment · `Ctrl+Alt+F` footnote · `Ctrl+Alt+D` endnote ·
`Ctrl+Shift+E` Track Changes · `Esc` leave a header, footer or note

### What .docx content is kept

Read and written: paragraphs, headings, Title, fonts (including theme fonts),
sizes, colours, highlight and shading, bold/italic/underline/strike,
sub/superscript, alignment, line spacing, paragraph spacing, indents,
bullet and numbered lists (nested, with start numbers), tables (merged cells,
column widths, cell shading), pictures (PNG/JPEG/GIF/BMP; WebP/SVG are
converted to PNG on save; EMF/WMF are kept as they are), wrapped pictures,
hyperlinks, page and line breaks, tabs, sections with their own page size,
orientation and margins (next-page and continuous breaks), columns,
headers and footers (default, first page, even pages) with page-number fields,
footnotes, endnotes, comments, tracked insertions and deletions, and text boxes.

Known limits:

- A text box opens in line with the text, at its own width; its position on the
  page is not kept. Pictures wrapped "Behind" or "In Front of" text are laid out
  like "Square". A wrapped picture keeps left/center/right placement, not an
  exact offset.
- Sections: all sections share one set of headers and footers (a section that
  has its own opens with the last section's), and page numbers don't restart.
  Even and odd page section breaks open as next-page breaks. Columns are of
  equal width, without a line between them; the browser balances the columns
  on each page, so a page that is not full (the last of a section) comes out
  balanced even where Word would fill the first column first. Pages of
  different widths are lined up on the left, not centred.
- Printing a document whose later pages are wider than its first page (a
  portrait document with a landscape section) prints every page scaled down to
  the first page's width: the web view lays the document out at the width of
  its first page. Printing the saved .docx from Word avoids this.
- Track Changes records typed and deleted text. Formatting changes, and
  paragraphs split or joined while tracking, are not recorded as changes.
  Comment replies and resolved state are not kept.
- Pages are laid out by the web view, not by Word. Chaapa uses each font's own
  line height and turns off kerning and ligatures as Word does by default, so
  pages usually break where Word breaks them. A long line can still wrap one word
  earlier or later, which can move a page break by a line. A table row that
  reaches past the page end breaks across it between lines in each cell, as in
  Word, unless it is set to Keep Row Together ("Allow row to break across pages"
  off). Header rows are not repeated on the next page.

## Project layout

```
core/        Rust library: .docx <-> document model (+ tests, + chaapa-cli)
src-tauri/   Rust desktop app: window, native Open/Save dialogs, file access
src/         Editor UI (TypeScript, TipTap/ProseMirror) shown in WebView2
index.html   Ribbon, page, status bar
```

The Rust core does all the .docx work: it unzips the package, resolves styles,
theme fonts and numbering, and produces the editor's document model; on save it
writes `document.xml`, `styles.xml`, `numbering.xml`, relationships and media
back into a new package.

## Building on Windows

Prerequisites (one time):

1. [Rust](https://rustup.rs) (choose the default MSVC toolchain)
2. [Node.js 20+](https://nodejs.org)
3. *Microsoft C++ Build Tools* ("Desktop development with C++"). Windows 10/11
   already ship the WebView2 runtime.

Then, in the project folder:

```bash
npm install
```

```bash
npx tauri build
```

This produces:

- `target\release\chaapa.exe`: the app itself; runs without installing
- `target\release\bundle\nsis\Chaapa_0.1.0_x64-setup.exe`: installer (sets up the `.docx` "Open with" association)
- `target\release\bundle\msi\Chaapa_0.1.0_x64_en-US.msi`: MSI installer

To run in development with hot reload:

```bash
npx tauri dev
```

Every push also builds the Windows installer on GitHub Actions
(`.github/workflows/windows.yml`); download it from the run's **Artifacts**.

## Tests

```bash
cargo test -p chaapa-core
```

The converter can also be used from the command line:

```bash
cargo run -p chaapa-core --bin chaapa-cli -- import file.docx > file.json
```
