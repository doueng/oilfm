//! `file://` URIs, as drag and drop (`text/uri-list`), `xdg-open` and portals use them.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// The `file://` URI of an absolute path: bytes outside RFC 3986's unreserved set and `/` are
/// percent-encoded, so spaces, `#`, `%` and non-UTF-8 names survive.
pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes `%XX` escapes; a malformed escape is kept as written.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit() {
            let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(bytes[i + 1]) * 16 + hex(bytes[i + 2]));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_file_uris() {
        assert_eq!(percent_decode("/home/a%20b/%C3%A5"), "/home/a b/å");
        assert_eq!(percent_decode("/x%2"), "/x%2");
    }

    #[test]
    fn encodes_and_round_trips() {
        let path = Path::new("/home/u/my file #1 100%/å.png");
        let uri = file_uri(path);
        assert_eq!(uri, "file:///home/u/my%20file%20%231%20100%25/%C3%A5.png");
        assert_eq!(percent_decode(&uri["file://".len()..]), path.to_str().unwrap());
    }
}
