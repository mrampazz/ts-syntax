# ts-syntax

A buffer-agnostic Tree-sitter layer for text editors with Neovim-compatible query support. It bridges a generic text source to Tree-sitter parsing, syntax highlighting, text objects, breadcrumbs, and structural node motions-without requiring Neovim or a Lua runtime, and without coupling to a specific rope or buffer implementation.

## What It Aims to Do

* **Stay buffer-agnostic:** Abstract text access behind the `Source` trait and edits behind `SyntaxEdit` so any rope, gap buffer, or string-backed buffer can be plugged in.
* **Support Neovim-style `.scm` queries without Neovim:** Load `highlights.scm` and `textobjects.scm` queries with `; inherits:` / `; extends` resolution and translate common `#lua-match?`, `#not-lua-match?`, and `make-range!` rules in pure Rust.
* **Provide editor-level syntax operations:** Expose `Syntax` methods for incremental reparsing (`update`), line highlight spans (`spans`), text-object queries (`objects`), scope breadcrumbs (`breadcrumb`), leaf/node inspection (`leaf_at`, `node_at`), and structural AST motions (`node_motion`).

## Usage

1. Implement `Source` on your buffer type and map buffer changes to `SyntaxEdit`.
2. Configure `Languages::new(parser_dir, query_dirs)` with directories containing compiled parser libraries and `.scm` queries.
3. Load a `Highlighter` via `Languages::get`, wrap it in `Syntax::new`, call `update` after edits, and query `spans`, `objects`, `breadcrumb`, or `node_motion`.

## License

MIT OR Apache-2.0