//! The freedesktop trash, through the `trash` crate.

use std::io;
use std::path::Path;

pub struct Freedesktop;

impl oilfm_core::exec::Trash for Freedesktop {
    fn trash(&mut self, path: &Path) -> io::Result<()> {
        trash::delete(path).map_err(|e| io::Error::other(e.to_string()))
    }
}
