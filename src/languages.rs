use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use tree_sitter::Language;

use crate::highlighter::Highlighter;

/// Loaded highlighters by language name; `None` caches a load that failed.
/// A missing parser isn't cached, so `:ts-install` takes effect without a restart.
#[derive(Default)]
pub struct Languages {
    parser_dir: PathBuf,
    query_dirs: Vec<PathBuf>,
    loaded: HashMap<String, Option<Arc<Highlighter>>>,
}

impl Languages {
    pub fn new(parser_dir: PathBuf, query_dirs: Vec<PathBuf>) -> Self {
        Self {
            parser_dir,
            query_dirs,
            loaded: HashMap::new(),
        }
    }

    pub fn insert(&mut self, lang: &str, highlighter: Highlighter) {
        self.loaded
            .insert(lang.to_string(), Some(Arc::new(highlighter)));
    }

    pub fn get(&mut self, lang: &str) -> Result<Option<Arc<Highlighter>>, String> {
        if let Some(h) = self.loaded.get(lang) {
            return Ok(h.clone());
        }
        let result = load_from(&self.parser_dir, &self.query_dirs, lang);
        if !matches!(result, Ok(None)) {
            self.loaded
                .insert(lang.to_string(), result.as_ref().ok().cloned().flatten());
        }
        result
    }
}

fn load_from(
    parser_dir: &Path,
    query_dirs: &[PathBuf],
    lang: &str,
) -> Result<Option<Arc<Highlighter>>, String> {
    let lib = parser_dir.join(format!("{lang}.so"));
    if !lib.exists() {
        return Ok(None);
    }
    let Some(source) = read_query(query_dirs, lang, "highlights.scm", 0) else {
        return Ok(None);
    };
    // SAFETY: a parser dylib built for Tree-sitter exports `tree_sitter_<lang>` with this signature.
    let language = unsafe {
        let library =
            libloading::Library::new(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
        let symbol = format!("tree_sitter_{}", lang.replace('-', "_"));
        let f: libloading::Symbol<unsafe extern "C" fn() -> *const ()> = library
            .get(symbol.as_bytes())
            .map_err(|e| format!("{}: {e}", lib.display()))?;
        let language = Language::new(tree_sitter_language::LanguageFn::from_raw(*f));
        // The Language points into the library for the rest of the process.
        std::mem::forget(library);
        language
    };
    let textobjects = read_query(query_dirs, lang, "textobjects.scm", 0)
        .ok_or_else(|| format!("no textobjects query found for {lang}"));
    Highlighter::new(language, &source)
        .map(|h| Some(Arc::new(h.with_textobjects(textobjects))))
        .map_err(|e| format!("{lang} highlights: {e}"))
}

/// The tree-sitter language name for a file, by extension; unknown extensions are tried as-is.
pub fn language_for(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    Some(
        match ext {
            "rs" => "rust",
            "py" => "python",
            "js" | "mjs" | "cjs" | "jsx" => "javascript",
            "ts" | "mts" | "cts" => "typescript",
            "h" => "c",
            "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
            "sh" | "zsh" => "bash",
            "md" => "markdown",
            "yml" => "yaml",
            "rb" => "ruby",
            "ex" | "exs" => "elixir",
            "hs" => "haskell",
            "kt" => "kotlin",
            "cs" => "c_sharp",
            "ml" => "ocaml",
            "jl" => "julia",
            "scm" => "query",
            ext => ext,
        }
        .to_string(),
    )
}

/// `lang`'s highlights query the nvim way: the first file without `; extends`
/// wins, `; inherits: a,b` queries go before it, `; extends` files go after.
fn read_query(dirs: &[PathBuf], lang: &str, file: &str, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let mut extensions = Vec::new();
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join(lang).join(file)) else {
            continue;
        };
        if modeline(&text, "extends").is_some() {
            extensions.push(text);
            continue;
        }
        let mut out = String::new();
        for parent in modeline(&text, "inherits")
            .into_iter()
            .flat_map(|l| l.split(','))
        {
            let parent = parent.trim().trim_matches(|c| c == '(' || c == ')');
            out += &read_query(dirs, parent, file, depth + 1).unwrap_or_default();
            out.push('\n');
        }
        out += &text;
        for extension in extensions {
            out.push('\n');
            out += &extension;
        }
        return Some(out);
    }
    None
}

/// The value of a `; <key>: ...` modeline in the query's leading comment lines (`Some("")` for a bare `; extends`).
fn modeline<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .take_while(|l| l.starts_with(';'))
        .find_map(|l| l.trim_start_matches(';').trim().strip_prefix(key))
        .map(|rest| rest.trim_start_matches(':').trim())
}
