// Library: books and the folders they were found in.
// File: %APPDATA%\pdfbook\library.txt, one record per line, tab separated:
//   B<TAB>opened_unix<TAB>page<TAB>pages<TAB>path
//   F<TAB>folder
// The older progress.txt ("page<TAB>path") is migrated on first load.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    pub path: PathBuf,
    pub opened: u64, // unix seconds of last open, 0 = never opened
    pub page: usize, // last page read (0-based)
    pub pages: usize,
}

#[derive(Default, Clone, Debug)]
pub struct Library {
    pub books: Vec<Book>,
    pub folders: Vec<PathBuf>,
    // Books the user removed from the library; the folder scan skips them.
    pub hidden: Vec<PathBuf>,
    // Display names the user gave books (rename). Files on disk are not renamed.
    pub names: Vec<(PathBuf, String)>,
}

fn data_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("pdfbook");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Library {
    pub fn load() -> Self {
        let mut lib = Library::default();
        let Some(dir) = data_dir() else { return lib };
        if let Ok(text) = std::fs::read_to_string(dir.join("library.txt")) {
            for line in text.lines() {
                let parts: Vec<&str> = line.splitn(5, '\t').collect();
                match parts.as_slice() {
                    ["B", opened, page, pages, path] => lib.books.push(Book {
                        path: PathBuf::from(path),
                        opened: opened.parse().unwrap_or(0),
                        page: page.parse().unwrap_or(0),
                        pages: pages.parse().unwrap_or(0),
                    }),
                    ["F", folder] => lib.folders.push(PathBuf::from(folder)),
                    ["X", path] => lib.hidden.push(PathBuf::from(path)),
                    ["N", path, name] => lib.names.push((PathBuf::from(path), name.to_string())),
                    _ => {}
                }
            }
        } else if let Ok(text) = std::fs::read_to_string(dir.join("progress.txt")) {
            for line in text.lines() {
                if let Some((page, path)) = line.split_once('\t') {
                    lib.books.push(Book {
                        path: PathBuf::from(path),
                        opened: 0,
                        page: page.parse().unwrap_or(0),
                        pages: 0,
                    });
                }
            }
        }
        lib
    }

    pub fn save(&self) {
        let Some(dir) = data_dir() else { return };
        let mut text = String::new();
        for b in &self.books {
            text.push_str(&format!("B\t{}\t{}\t{}\t{}\n", b.opened, b.page, b.pages, b.path.display()));
        }
        for f in &self.folders {
            text.push_str(&format!("F\t{}\n", f.display()));
        }
        for h in &self.hidden {
            text.push_str(&format!("X\t{}\n", h.display()));
        }
        for (p, n) in &self.names {
            text.push_str(&format!("N\t{}\t{}\n", p.display(), n));
        }
        let _ = std::fs::write(dir.join("library.txt"), text);
    }

    // Name shown in the library: the user's name if set, otherwise the file name.
    pub fn title_for(&self, path: &Path) -> String {
        match self.names.iter().find(|(p, _)| p == path) {
            Some((_, n)) => n.clone(),
            None => path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        }
    }

    // Set a display name. An empty name goes back to the file name.
    pub fn rename(&mut self, path: &Path, name: &str) {
        let name = name.trim();
        self.names.retain(|(p, _)| p != path);
        if !name.is_empty() {
            self.names.push((path.to_path_buf(), name.to_string()));
        }
        self.save();
    }

    pub fn get(&self, path: &Path) -> Option<&Book> {
        self.books.iter().find(|b| b.path == path)
    }

    // Record that a book was opened or read to a page. Opening a hidden book shows it again.
    pub fn touch(&mut self, path: &Path, page: usize, pages: usize) {
        self.hidden.retain(|h| h != path);
        let now = now_unix();
        match self.books.iter_mut().find(|b| b.path == path) {
            Some(b) => {
                b.page = page;
                b.pages = pages;
                b.opened = now;
            }
            None => self.books.push(Book { path: path.to_path_buf(), opened: now, page, pages }),
        }
    }

    // Add PDFs found in the library folders (recursive, bounded). Saves if anything new.
    pub fn scan(&mut self) {
        let mut found = Vec::new();
        for folder in self.folders.clone() {
            collect_pdfs(&folder, 0, &mut found);
        }
        let mut changed = false;
        for path in found {
            if self.hidden.contains(&path) {
                continue;
            }
            if !self.books.iter().any(|b| b.path == path) {
                self.books.push(Book { path, opened: 0, page: 0, pages: 0 });
                changed = true;
            }
        }
        if changed {
            self.save();
        }
    }

    // Remove a book from the library (the PDF file itself is kept).
    pub fn remove(&mut self, path: &Path) {
        self.books.retain(|b| b.path != path);
        if !self.hidden.iter().any(|h| h == path) {
            self.hidden.push(path.to_path_buf());
        }
        self.save();
    }

    // Recently read first, then never-opened books by title.
    pub fn sorted(&self) -> Vec<Book> {
        let mut v = self.books.clone();
        v.sort_by(|a, b| {
            b.opened
                .cmp(&a.opened)
                .then_with(|| self.title_for(&a.path).to_lowercase().cmp(&self.title_for(&b.path).to_lowercase()))
        });
        v
    }

    pub fn add_folder(&mut self, folder: PathBuf) {
        if !self.folders.contains(&folder) {
            self.folders.push(folder);
        }
        self.scan();
        self.save();
    }
}

fn collect_pdfs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 5 || out.len() > 5000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_pdfs(&path, depth + 1, out);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            out.push(path);
        }
    }
}
