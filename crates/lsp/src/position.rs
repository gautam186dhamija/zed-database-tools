//! Converts between byte offsets and LSP positions, whose columns count
//! UTF-16 units.

use tower_lsp_server::ls_types::Position;

fn units(text: &str) -> u32 {
    u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX)
}

/// Positions past the end of a line or the text are clamped to it.
pub fn offset(text: &str, position: Position) -> usize {
    let mut start = 0;
    for _ in 0..position.line {
        match text[start..].find('\n') {
            Some(newline) => start += newline + 1,
            None => return text.len(),
        }
    }
    let line = text[start..].split('\n').next().unwrap_or_default();
    let line = line.strip_suffix('\r').unwrap_or(line);
    let mut column = 0;
    for (index, c) in line.char_indices() {
        if column >= position.character {
            return start + index;
        }
        column += u32::try_from(c.len_utf16()).unwrap_or(2);
    }
    start + line.len()
}

/// `offset` must be a character boundary.
pub fn position(text: &str, offset: usize) -> Position {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line = u32::try_from(before.matches('\n').count()).unwrap_or(u32::MAX);
    Position::new(line, units(&before[line_start..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_utf16_units() {
        // `😀` is two UTF-16 units and four bytes.
        let text = "a\r\n😀é x\nz";
        for (byte, line, character) in [(0, 0, 0), (3, 1, 0), (7, 1, 2), (9, 1, 3), (12, 2, 0)] {
            assert_eq!(position(text, byte), Position::new(line, character));
            assert_eq!(offset(text, Position::new(line, character)), byte);
        }
        assert_eq!(offset(text, Position::new(0, 99)), 1);
        assert_eq!(offset(text, Position::new(9, 0)), text.len());
    }
}
