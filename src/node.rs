use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAt {
    pub range: Range<usize>,
    pub prev: Option<Range<usize>>,
    pub next: Option<Range<usize>>,
    pub parent: Option<Range<usize>>,
    pub inner: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeMotion {
    Parent,
    Child,
    Next,
    Prev,
}
