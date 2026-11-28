//! Splits SQL into tokens with their positions. It never fails: unfinished
//! input, which is normal while typing, still produces tokens.

use std::ops::Range;

use zed_db_proto::Dialect;

use crate::splitter::{skip_comment, skip_token};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// An unquoted identifier or keyword.
    Word,
    /// A quoted identifier: `"…"`, or MySQL's backticks.
    Quoted,
    /// A string, number or dollar-quoted body.
    Literal,
    Comment,
    Punctuation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Range<usize>,
}

pub fn lex(text: &str, dialect: Dialect) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if let Some(end) = skip_comment(bytes, i, dialect) {
            tokens.push(Token {
                kind: TokenKind::Comment,
                span: i..end,
            });
            i = end;
            continue;
        }
        let end = skip_token(bytes, i, dialect);
        let byte = bytes[i];
        let mysql = dialect == Dialect::MySql;
        let kind = if byte == if mysql { b'`' } else { b'"' } {
            TokenKind::Quoted
        } else if byte == b'\''
            // MySQL's `"…"` is a string.
            || (mysql && byte == b'"')
            || byte.is_ascii_digit()
            || (byte == b'$' && end > i + 1)
        {
            TokenKind::Literal
        } else if byte.is_ascii_alphabetic() || byte == b'_' || !byte.is_ascii() {
            // `E'…'` and Oracle's `q'…'` are strings, not words.
            if text[i..end].contains('\'') {
                TokenKind::Literal
            } else {
                TokenKind::Word
            }
        } else {
            TokenKind::Punctuation
        };
        tokens.push(Token { kind, span: i..end });
        i = end;
    }
    tokens
}
