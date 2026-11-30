# PDF Book

A small, always-on-top PDF reader for Windows, built for reading in a
picture-in-picture style window. Reading themes, a library of books found in
folders, text selection, highlights and notes that are saved into the PDF itself.

Current version: `pdfbook_dx/` (Dioxus desktop UI, PDFium rendering).
Earlier version: `pdfbook_src/` (egui UI, kept for reference).

## Features

- **Library:** add folders, PDFs are found recursively. Books are sorted by
  last read. Back returns to the last book you read.
- **Reading:** page slider, page counter, zoom, three themes (Light, Sepia,
  Night). Tap the page to hide or show the controls. The reading position is
  remembered per book.
- **Select and copy:** drag across text, then Copy puts it on the clipboard.
- **Highlight:** writes a highlight annotation into the PDF file.
- **Notes:** writes a sticky-note annotation (with your text) into the PDF file.
- **Always on top**, small window; file dialogs open in front of it.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| Left / Right, PageUp / PageDown, Space | previous / next page |
| Home / End | first / last page |
| T | cycle theme |
| H | show or hide controls |
| + / - | larger / smaller text |
| Ctrl+C | copy selection |
| Ctrl+N | add note to selection |
| Ctrl+O | open file |
| Ctrl+L | open or close library |
| Esc | clear selection, close note, leave library |

## Build (Windows)

The project builds with the GNU-LLVM toolchain, so no Visual Studio is needed.

1. Install Rust (rustup) and add the target:
   `rustup target add x86_64-pc-windows-gnullvm`
2. Download llvm-mingw (`llvm-mingw-*-ucrt-x86_64.zip`) from
   https://github.com/mstorsjo/llvm-mingw/releases and put its `bin` folder on `PATH`.
3. Get `pdfium.dll` from https://github.com/bblanchon/pdfium-binaries/releases
   (`pdfium-win-x64.tgz`, file `bin/pdfium.dll`) and place it next to the exe.
4. Build:

   ```
   cd pdfbook_dx
   cargo build --release --target x86_64-pc-windows-gnullvm
   ```

5. Copy `pdfbook_dx/target/x86_64-pc-windows-gnullvm/release/pdfbook_dx.exe`
   to a folder, together with `pdfium.dll` and `libunwind.dll` (from the
   llvm-mingw `bin` folder). Run the exe.

## Run

```
pdfbook.exe                       # opens the library
pdfbook.exe "C:\path\book.pdf"    # opens a book directly
```

Drop a PDF onto the window also works.

## Self-checks (no window)

```
pdfbook.exe --selftest "C:\path\book.pdf"   # writes a highlight and a note, reopens, checks them
pdfbook.exe --inspect "C:\path\book.pdf"    # lists highlights and notes per page
```

Results are written to `%TEMP%\pdfbook_selftest.txt` and
`%TEMP%\pdfbook_inspect.txt` (the exe is a GUI program, so it prints nothing).

## Data files

- Library and reading positions: `%APPDATA%\pdfbook\library.txt`
- Highlights and notes are stored inside the PDF file you read. Saving
  replaces the file through a temporary copy (`<name>.pdf.tmp`).

## Project layout

```
pdfbook_dx/      current app (Dioxus UI)
  src/main.rs    UI, reader and library views
  src/pdf.rs     PDFium rendering, selection, annotations, self-tests
  src/library.rs library store and folder scanning
pdfbook_src/     earlier app (egui UI), reference only
```

## Notes

- Highlights are written in the PDF, so the book file changes when you
  highlight. Keep a backup of books you care about.
- The UI uses the `icons` crate (Lucide icons for Dioxus).
