use regex::Regex;
use tree_sitter::{Language, Parser, Query, QueryPredicateArg};

#[derive(Debug, Clone, PartialEq)]
pub struct HlSpan {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub group: String,
}

pub struct Highlighter {
    pub language: Language,
    pub query: Query,
    /// Per pattern, the `#lua-match?` checks the tree-sitter crate leaves to us: (capture, regex, negated).
    pub lua_matches: Vec<Vec<(u32, Regex, bool)>>,
    /// Compiled `textobjects.scm`, or why there isn't one (shown when a jump needs it).
    pub textobjects: Result<Query, String>,
}

impl Highlighter {
    pub fn new(language: Language, source: &str) -> Result<Self, String> {
        Parser::new()
            .set_language(&language)
            .map_err(|e| e.to_string())?;
        let query = Query::new(&language, source).map_err(|e| e.to_string())?;
        let lua_matches = (0..query.pattern_count())
            .map(|i| {
                query
                    .general_predicates(i)
                    .iter()
                    .filter_map(|p| {
                        let negated = match &*p.operator {
                            "lua-match?" => false,
                            "not-lua-match?" => true,
                            _ => return None,
                        };
                        match &*p.args {
                            [
                                QueryPredicateArg::Capture(c),
                                QueryPredicateArg::String(pat),
                            ] => Some((*c, Regex::new(&lua_pattern_to_regex(pat)).ok()?, negated)),
                            _ => None,
                        }
                    })
                    .collect()
            })
            .collect();
        Ok(Self {
            language,
            query,
            lua_matches,
            textobjects: Err("no textobjects query".to_string()),
        })
    }

    /// `Err` here doesn't fail highlighting: it surfaces only when a jump or symbol list asks.
    pub fn with_textobjects(mut self, source: Result<String, String>) -> Self {
        self.textobjects = source
            .and_then(|s| Query::new(&self.language, &s).map_err(|e| format!("textobjects: {e}")));
        self
    }
}

/// nvim queries test text with Lua patterns; this covers what they use
/// (`%` classes and escapes, sets, lazy `-`).
fn lua_pattern_to_regex(pat: &str) -> String {
    let mut out = String::new();
    let mut in_set = false;
    let mut chars = pat.chars();
    while let Some(c) = chars.next() {
        match c {
            '%' => {
                let Some(n) = chars.next() else { break };
                let name = match n.to_ascii_lowercase() {
                    'a' => "alpha",
                    'd' => "digit",
                    'l' => "lower",
                    'u' => "upper",
                    's' => "space",
                    'w' => "alnum",
                    'x' => "xdigit",
                    'p' => "punct",
                    'c' => "cntrl",
                    _ => {
                        out.push_str(&regex::escape(&n.to_string()));
                        continue;
                    }
                };
                let neg = if n.is_ascii_uppercase() { "^" } else { "" };
                let class = format!("[:{neg}{name}:]");
                if in_set {
                    out.push_str(&class);
                } else {
                    out.push_str(&format!("[{class}]"));
                }
            }
            '[' if !in_set => {
                in_set = true;
                out.push('[');
            }
            ']' if in_set => {
                in_set = false;
                out.push(']');
            }
            '-' if !in_set => out.push_str("*?"),
            '\\' | '{' | '}' | '|' | '[' | '&' | '~' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

pub fn capture_noun(capture: &str) -> &str {
    let capture = capture.trim_start_matches('@');
    capture.split('.').next().unwrap_or(capture)
}
