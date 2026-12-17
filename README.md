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
| **Insert** | Tables (grid picker), pictures (button, paste, or drag and drop), links, page breaks, horizontal lines, today's date |
| **Table** | Insert/delete rows and columns, merge and split cells, header row, cell shading, column resize |
| **Layout** | Margins (Normal/Narrow/Moderate/Wide), Portrait/Landscape, Letter/A4/Legal/A5/Executive |
| **View** | Print Layout with real page breaks, zoom (Ctrl+wheel, slider), page width |
| **Editing** | Undo/redo, Find & Replace (match case), spell check, word count, "Page X of Y" |

### Keyboard shortcuts (same as Word)

`Ctrl+N` new · `Ctrl+O` open · `Ctrl+S` save · `F12` save as · `Ctrl+P` print ·
`Ctrl+Z / Ctrl+Y` undo/redo · `Ctrl+B / I / U` · `Ctrl+=` subscript ·
`Ctrl+Shift+=` superscript · `Ctrl+] / Ctrl+[` font size · `Ctrl+L / E / R / J` align ·
`Ctrl+1 / 2 / 5` line spacing · `Ctrl+Alt+1..4` headings · `Ctrl+Shift+N` Normal ·
`Ctrl+Space` clear formatting · `Ctrl+K` link · `Ctrl+Enter` page break ·
`Ctrl+F` find · `Ctrl+H` replace · `Ctrl+Click` open a link

### What .docx content is kept

Read and written: paragraphs, headings, Title, fonts (including theme fonts),
sizes, colours, highlight and shading, bold/italic/underline/strike,
sub/superscript, alignment, line spacing, paragraph spacing, indents,
bullet and numbered lists (nested, with start numbers), tables (merged cells,
column widths, cell shading), inline pictures (PNG/JPEG/GIF/BMP; WebP/SVG are
converted to PNG on save), hyperlinks, page and line breaks, tabs, page size,
orientation and margins.

Not supported yet: headers and footers, footnotes, comments, tracked changes,
text boxes, floating (wrapped) pictures, columns, EMF/WMF pictures. Their text
is skipped and the rest of the document opens normally. Because of this, **saving
a file that used those features drops them**.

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
