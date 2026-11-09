//! The vim layer over the editor.
//!
//! Adapted from zgui-editor's `examples/vim` (Apache-2.0, Copyright Leonard Seibold), with the
//! oil.nvim keys added to the grammar as [`actions::VimAction::App`].

pub mod actions;
pub mod keymap;
pub mod mode;
pub mod pending;
pub mod registers;
