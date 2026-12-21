//! A small local log of what CommaBird decided during each dictation (pieces cut
//! or skipped, safety checks, what was erased), so a bad dictation can be
//! explained afterwards. Treat this file as private. Errors can contain
//! provider messages. The optional report uses only fixed event labels.
//! Lives at %TEMP%\commabird-source-dictation.log (Windows) or $TMPDIR/commabird-source-dictation.log.

use std::io::Write;

const MAX_BYTES: u64 = 256 * 1024;

pub fn path() -> std::path::PathBuf {
    std::env::temp_dir().join("commabird-source-dictation.log")
}

/// Keep complete lines from the newer half. The midpoint can fall inside
/// a UTF-8 character, so find a newline in the bytes before slicing the text.
fn recent_lines(old: &str) -> &str {
    let mid = old.len() / 2;
    match old.as_bytes()[mid..].iter().position(|&b| b == b'\n') {
        Some(i) => &old[mid + i + 1..],
        None => "",
    }
}

pub fn log(line: &str) {
    crate::diagnostics::observe(line);
    let p = path();
    if std::fs::metadata(&p).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        // Keep the newer half.
        if let Ok(old) = std::fs::read_to_string(&p) {
            let _ = std::fs::write(&p, recent_lines(&old));
        }
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{secs} {line}");
    }
    log::info!("{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_whole_lines_across_unicode() {
        let old = "abcdé\nxyz\n";
        assert!(!old.is_char_boundary(old.len() / 2));
        assert_eq!(recent_lines(old), "xyz\n");
        assert_eq!(recent_lines("one line"), "");
    }
}
