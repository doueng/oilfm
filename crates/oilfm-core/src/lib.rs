//! oilfm-core: the parts of oilfm that touch no GUI.
//!
//! A directory is read into a [`listing::Snapshot`], rendered as text by [`buffer::render`], edited,
//! parsed back with [`buffer::parse`], diffed into a [`plan::Plan`] by [`plan::plan`], confirmed by
//! the user and run by [`exec::apply`].

pub mod buffer;
pub mod editor;
pub mod exec;
pub mod listing;
pub mod plan;
pub mod preview;
pub mod session;
pub mod uri;
