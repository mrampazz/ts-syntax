use std::{ops::Range, sync::Arc};

use crate::{
    edit::SyntaxEdit,
    highlighter::{Highlighter, HlSpan},
    node::{NodeAt, NodeMotion},
};
use tree_sitter::{
    InputEdit, Node, Parser, Point, QueryCursor, QueryPredicateArg, StreamingIterator, Tree,
};

pub mod edit;
pub mod highlighter;
pub mod languages;
pub mod node;

/// Minimal byte- and line-oriented text abstraction for syntax analysis.
/// Byte offsets are UTF-8 byte indices; columns are UTF-8 byte columns.
pub trait Source {
    fn len_bytes(&self) -> usize;
    fn len_lines(&self) -> usize;
    fn line_to_byte(&self, line: usize) -> usize;
    fn byte_to_line(&self, byte: usize) -> usize;
    /// Returns a non-empty chunk covering or starting at `byte`, or `None` at/past EOF.
    fn chunk_at_byte(&self, byte: usize) -> Option<(&str, usize)>; // (chunk, chunk_start_byte)
    /// Returns an iterator of UTF-8 byte slices covering `range`.
    fn byte_chunks<'a>(&'a self, range: Range<usize>) -> Box<dyn Iterator<Item = &'a [u8]> + 'a>;
    /// Returns the UTF-8 text of `range` as a `String`.
    fn slice_to_string(&self, range: Range<usize>) -> String;
    /// Returns `true` if every character in `range` is ASCII punctuation.
    fn is_all_ascii_punctuation(&self, range: Range<usize>) -> bool;
}

pub struct Syntax {
    pub highlighter: Arc<Highlighter>,
    parser: Parser,
    pub(crate) tree: Option<Tree>,
    doc_id: Option<u64>,
}

impl Syntax {
    pub fn new(highlighter: Arc<Highlighter>) -> Self {
        let mut parser = Parser::new();
        parser
            .set_language(&highlighter.language)
            .expect("checked in Highlighter::new");
        Self {
            highlighter,
            parser,
            tree: None,
            doc_id: None,
        }
    }

    /// Whether this tree was built for `highlighter` (a renamed buffer can change language).
    pub fn uses(&self, highlighter: &Arc<Highlighter>) -> bool {
        Arc::ptr_eq(&self.highlighter, highlighter)
    }

    /// Reparses after pending edits, incrementally unless the document ID changed.
    pub fn update<S: Source, I>(&mut self, doc_id: u64, edits: I, src: &S)
    where
        I: IntoIterator<Item = SyntaxEdit>,
    {
        let edits: Vec<SyntaxEdit> = edits.into_iter().collect();
        if self.doc_id != Some(doc_id) {
            self.doc_id = Some(doc_id);
            self.tree = None;
        } else if edits.is_empty() {
            return;
        }

        if let Some(tree) = &mut self.tree {
            for edit in edits {
                tree.edit(&InputEdit::from(edit));
            }
        }

        let mut read = |byte: usize, _: Point| -> &[u8] {
            match src.chunk_at_byte(byte) {
                Some((chunk, chunk_start)) => {
                    let offset = byte.saturating_sub(chunk_start);
                    chunk.as_bytes().get(offset..).unwrap_or(&[])
                }
                None => &[],
            }
        };

        self.tree = self
            .parser
            .parse_with_options(&mut read, self.tree.as_ref(), None);
    }

    /// Highlight spans for `line_count` lines from `first_line`, split per line.
    pub fn spans<S: Source>(&self, src: &S, first_line: usize, line_count: usize) -> Vec<HlSpan> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let total_lines = src.len_lines();
        let line_end = |line: usize| {
            if line + 1 < total_lines {
                src.line_to_byte(line + 1)
            } else {
                src.len_bytes()
            }
        };
        let start_byte = src.line_to_byte(first_line.min(total_lines));
        let end_byte = line_end(first_line + line_count.max(1) - 1);
        let h = &self.highlighter;

        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(start_byte..end_byte);
        let mut captures = cursor.captures(&h.query, tree.root_node(), |node: Node| {
            src.byte_chunks(node.byte_range())
        });

        let mut spans = Vec::new();
        while let Some((m, i)) = captures.next() {
            let cap = m.captures()[*i];
            let name = h.query.capture_names()[cap.index as usize];
            // `_`-prefixed captures only feed predicates; spell/conceal aren't colors.
            if name.starts_with('_') || matches!(name, "spell" | "nospell" | "conceal") {
                continue;
            }
            let passes = h.lua_matches[m.pattern_index]
                .iter()
                .all(|(id, re, negated)| {
                    m.nodes_for_capture_index(*id)
                        .all(|n| re.is_match(&src.slice_to_string(n.byte_range())) != *negated)
                });
            if !passes {
                continue;
            }
            let (mut pos, end) = (
                cap.node.start_byte().max(start_byte),
                cap.node.end_byte().min(end_byte),
            );
            while pos < end {
                let line = src.byte_to_line(pos);
                let line_start = src.line_to_byte(line);
                let stop = end.min(line_end(line));
                spans.push(HlSpan {
                    line: line - first_line,
                    start: pos - line_start,
                    end: stop - line_start,
                    group: name.to_string(),
                });
                pos = stop;
            }
        }
        spans
    }

    /// Every `@capture` text object overlapping `bytes`, as (byte range, first captured node), by start.
    pub fn objects<S: Source>(
        &self,
        src: &S,
        capture: &str,
        bytes: Range<usize>,
    ) -> Result<Vec<(Range<usize>, Node<'_>)>, String> {
        if let Some(group) = capture.strip_prefix('@') {
            return Ok(self.highlight_objects(src, group, bytes));
        }
        let query = self
            .highlighter
            .textobjects
            .as_ref()
            .map_err(Clone::clone)?;
        let Some(tree) = &self.tree else {
            return Ok(Vec::new());
        };
        let index = query.capture_index_for_name(capture);
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes);
        let mut matches = cursor.matches(query, tree.root_node(), |node: Node| {
            src.byte_chunks(node.byte_range())
        });
        let mut out: Vec<(Range<usize>, Node)> = Vec::new();
        // shortcut: nvim-only predicates (`#has-ancestor?`...) are ignored, so a few patterns over-match.
        while let Some(m) = matches.next() {
            if let Some(index) = index {
                let mut nodes = m.nodes_for_capture_index(index);
                if let Some(first) = nodes.next() {
                    let (start, end) = nodes
                        .fold((first.start_byte(), first.end_byte()), |(s, e), n| {
                            (s.min(n.start_byte()), e.max(n.end_byte()))
                        });
                    out.push((start..end, first));
                }
            }
            // Older queries build ranges with `(#make-range! "name" @from @to)`.
            for p in query.general_predicates(m.pattern_index) {
                if let (
                    "make-range!",
                    [
                        QueryPredicateArg::String(name),
                        QueryPredicateArg::Capture(a),
                        QueryPredicateArg::Capture(b),
                    ],
                ) = (&*p.operator, &*p.args)
                    && &**name == capture
                    && let (Some(a), Some(b)) = (
                        m.nodes_for_capture_index(*a).next(),
                        m.nodes_for_capture_index(*b).next(),
                    )
                {
                    out.push((a.start_byte()..b.end_byte(), a));
                }
            }
        }
        out.sort_by_key(|(r, _)| (r.start, r.end));
        out.dedup_by(|a, b| a.0 == b.0);
        Ok(out)
    }

    /// The class / function / if / loop nodes around `byte`, outermost first, as (label, byte range).
    /// A label is the node's `name` field (`Foo`, `add`), else what it is (`if`, `loop`, `fn`).
    pub fn breadcrumb<S: Source>(&self, src: &S, byte: usize) -> Vec<(String, Range<usize>)> {
        let mut crumbs = Vec::new();
        for (capture, fallback) in [
            ("class.outer", "class"),
            ("function.outer", "fn"),
            ("conditional.outer", "if"),
            ("loop.outer", "loop"),
        ] {
            let Ok(objects) = self.objects(src, capture, byte..byte + 1) else {
                return Vec::new();
            };
            for (r, node) in objects
                .into_iter()
                .filter(|(r, _)| r.start <= byte && byte < r.end)
            {
                let name = node
                    .child_by_field_name("name")
                    .map(|n| src.slice_to_string(n.byte_range()));
                crumbs.push((name.unwrap_or_else(|| fallback.to_string()), r));
            }
        }
        crumbs.sort_by_key(|(_, r)| (r.start, std::cmp::Reverse(r.end)));
        crumbs.dedup_by(|a, b| a.1 == b.1);
        crumbs
    }

    /// The smallest named node around `bytes`, if it has no named children (comment, string
    /// content, Markdown inline text): a candidate prose region.
    pub fn leaf_at(&self, bytes: Range<usize>) -> Option<Range<usize>> {
        let node = self
            .tree
            .as_ref()?
            .root_node()
            .named_descendant_for_byte_range(bytes.start, bytes.end)?;
        (node.named_child_count() == 0 && !node.is_error()).then(|| node.byte_range())
    }

    /// The node `bytes` selects exactly, if any: its range and its neighbours', for structural edits.
    pub fn node_at<S: Source>(&self, src: &S, bytes: Range<usize>) -> Option<NodeAt> {
        let node = self
            .tree
            .as_ref()?
            .root_node()
            .named_descendant_for_byte_range(bytes.start, bytes.end)?;
        if node.byte_range() != bytes || node.is_error() || node.is_missing() {
            return None;
        }
        let near = |motion| self.node_motion(bytes.clone(), motion).map(|(r, _)| r);
        // An edge leaf that's unnamed or pure punctuation (`(`, `{`, a named `string_start`) is a delimiter.
        let delimiter = |n: Option<Node>| {
            let n = n.filter(|n| n.child_count() == 0 && n.byte_range() != bytes)?;
            let punct = src.is_all_ascii_punctuation(n.byte_range());
            (!n.is_named() || punct).then(|| n.byte_range())
        };
        let last = node.child_count().saturating_sub(1) as u32;
        let inner_start = delimiter(node.child(0)).map_or(bytes.start, |r| r.end);
        let inner_end = delimiter(node.child(last))
            .filter(|r| r.start >= inner_start)
            .map_or(bytes.end, |r| r.start);
        Some(NodeAt {
            range: bytes.clone(),
            prev: near(NodeMotion::Prev),
            next: near(NodeMotion::Next),
            parent: near(NodeMotion::Parent),
            inner: inner_start..inner_end,
        })
    }

    /// Outermost nodes the highlights query captures as `@group` (or `@group.*`), by start.
    fn highlight_objects<S: Source>(
        &self,
        src: &S,
        group: &str,
        bytes: Range<usize>,
    ) -> Vec<(Range<usize>, Node<'_>)> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let query = &self.highlighter.query;
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes);
        let mut captures = cursor.captures(query, tree.root_node(), |node: Node| {
            src.byte_chunks(node.byte_range())
        });
        let mut found: Vec<(Range<usize>, Node)> = Vec::new();
        while let Some((m, i)) = captures.next() {
            let cap = m.captures()[*i];
            let name = query.capture_names()[cap.index as usize];
            if name == group
                || name
                    .strip_prefix(group)
                    .is_some_and(|rest| rest.starts_with('.'))
            {
                found.push((cap.node.byte_range(), cap.node));
            }
        }
        // Outermost first at each start, then drop anything inside the last kept one (escapes in strings...).
        found.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
        let mut out: Vec<(Range<usize>, Node)> = Vec::new();
        for (r, n) in found {
            if out.last().is_none_or(|(last, _)| r.start >= last.end) {
                out.push((r, n));
            }
        }
        out
    }

    /// Lands only on named nodes, never `ERROR`/`MISSING` ones, so half-typed code
    /// still moves between the parts that did parse. The flag: the node contains a parse error.
    pub fn node_motion(
        &self,
        bytes: Range<usize>,
        motion: NodeMotion,
    ) -> Option<(Range<usize>, bool)> {
        let usable = |n: &Node| !n.is_error() && !n.is_missing();
        let root = self.tree.as_ref()?.root_node();
        let node = root.named_descendant_for_byte_range(bytes.start, bytes.end)?;
        let exact = node.byte_range() == bytes;
        // Climb through wrappers that cover the same text, so a sibling move works from any of them.
        let sibling = |forward: bool| {
            fn step<'t>(n: Node<'t>, forward: bool) -> Option<Node<'t>> {
                if forward {
                    n.next_named_sibling()
                } else {
                    n.prev_named_sibling()
                }
            }
            let mut n = node;
            loop {
                let mut s = step(n, forward);
                while let Some(x) = s.filter(|x| !usable(x)) {
                    s = step(x, forward);
                }
                if s.is_some() {
                    return s;
                }
                n = n.parent().filter(|p| p.byte_range() == n.byte_range())?;
            }
        };
        let target = match motion {
            NodeMotion::Parent if !exact && usable(&node) => Some(node),
            NodeMotion::Parent => {
                let mut n = node;
                loop {
                    n = n.parent()?;
                    if n.byte_range() != bytes && usable(&n) {
                        break Some(n);
                    }
                }
            }
            NodeMotion::Child if exact => {
                let mut cursor = node.walk();
                let first = node.named_children(&mut cursor).find(|c| usable(c));
                first
            }
            NodeMotion::Child => root
                .named_descendant_for_byte_range(bytes.start, bytes.start)
                .filter(|n| {
                    let r = n.byte_range();
                    usable(n) && r != bytes && bytes.start <= r.start && r.end <= bytes.end
                }),
            NodeMotion::Next => sibling(true),
            NodeMotion::Prev => sibling(false),
        };
        target.map(|n| (n.byte_range(), n.has_error()))
    }
}
