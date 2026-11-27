use tree_sitter::{InputEdit, Point};

/// Byte- and point-based edit description for incremental Tree-sitter updates.
/// Column offsets are UTF-8 byte columns from the start of `row`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntaxEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start: (usize, usize),
    pub old_end: (usize, usize),
    pub new_end: (usize, usize),
}

impl From<SyntaxEdit> for InputEdit {
    fn from(edit: SyntaxEdit) -> Self {
        let to_point = |(row, column): (usize, usize)| Point { row, column };
        Self {
            start_byte: edit.start_byte,
            old_end_byte: edit.old_end_byte,
            new_end_byte: edit.new_end_byte,
            start_position: to_point(edit.start),
            old_end_position: to_point(edit.old_end),
            new_end_position: to_point(edit.new_end),
        }
    }
}
