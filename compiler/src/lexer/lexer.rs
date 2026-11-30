use crate::lexer::token::{Token, TokenKind};
use crate::source::span::Span;

pub struct Lexer<'source> {
    source: &'source str,
    position: usize,
}

impl<'source> Lexer<'source> {
    pub fn source(&self) -> &'source str {
        self.source
    }
    pub fn position(&self) -> usize {
        self.position
    }
    pub fn new(source: &'source str) -> Self {
        Self {
            source,
            position: 0,
        }
    }

    pub fn is_at_end(&self) -> bool {
        self.position() >= self.source().len()
    }

    pub fn peek(&self) -> Option<char> {
        self.source()[self.position()..].chars().next()
    }

    pub fn advance(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.position += character.len_utf8();

        Some(character)
    }

    pub fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.advance();
        }
    }

    pub fn next_token(&mut self) -> Token {
        loop {
            self.skip_whitespace();
            let start = self.position;
            let tail = &self.source[start..];
            if tail.starts_with("//") {
                self.position += tail.find('\n').unwrap_or(tail.len());
                continue;
            }
            if let Some(comment) = tail.strip_prefix("/*") {
                if let Some(end) = comment.find("*/") {
                    self.position += end + 4;
                    continue;
                }
                self.position = self.source.len();
                return Token::new(TokenKind::Unknown, Span::new(start, self.position));
            }
            break;
        }

        let start = self.position;
        let Some(ch) = self.advance() else {
            return Token::new(TokenKind::EndOfFile, Span::new(start, start));
        };
        let kind = if ch.is_alphabetic() || ch == '_' {
            while self.peek().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                self.advance();
            }
            match &self.source[start..self.position] {
                "func" => TokenKind::Func,
                "let" => TokenKind::Let,
                "class" | "interface" | "override" | "return" | "mut" | "const" | "if" | "else"
                | "while" | "for" | "in" | "loop" | "break" | "continue" | "match" | "true"
                | "false" | "nil" | "export" | "import" | "as" | "static" | "abstract"
                | "private" | "protected" | "public" => TokenKind::Keyword,
                _ => TokenKind::Identifier,
            }
        } else if ch.is_ascii_digit() {
            if ch == '0' && matches!(self.peek(), Some('x' | 'b' | 'o')) {
                self.advance();
                while self
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    self.advance();
                }
                TokenKind::Integer
            } else {
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '_') {
                    self.advance();
                }
                let mut kind = TokenKind::Integer;
                if self.source[self.position..].starts_with('.')
                    && self
                        .source
                        .as_bytes()
                        .get(self.position + 1)
                        .is_some_and(u8::is_ascii_digit)
                {
                    kind = TokenKind::Float;
                    self.advance();
                    while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '_') {
                        self.advance();
                    }
                }
                if matches!(self.peek(), Some('e' | 'E')) {
                    kind = TokenKind::Float;
                    self.advance();
                    if matches!(self.peek(), Some('+' | '-')) {
                        self.advance();
                    }
                    while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '_') {
                        self.advance();
                    }
                }
                kind
            }
        } else if ch == '\'' {
            let scalar = self.advance();
            if scalar == Some('\\') {
                self.advance();
            }
            if scalar.is_some() && self.peek() == Some('\'') {
                self.advance();
                TokenKind::Character
            } else {
                TokenKind::Unknown
            }
        } else if ch == '"' {
            if self.string_end() {
                TokenKind::String
            } else {
                TokenKind::Unknown
            }
        } else if let Some(op) = [
            ">>>=", ">>>", "<<=", ">>=", "**=", "...", "..=", "==", "!=", "<=", ">=", "->", "=>",
            ":=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "**", "&&", "||", "<<", ">>",
            "??", "?.", "..", "::", "|>",
        ]
        .iter()
        .find(|op| self.source[start..].starts_with(**op))
        {
            self.position = start + op.len();
            TokenKind::Operator
        } else {
            match ch {
                '(' => TokenKind::LeftParenthesis,
                ')' => TokenKind::RightParenthesis,
                '{' => TokenKind::LeftBrace,
                '}' => TokenKind::RightBrace,
                '+' => TokenKind::Plus,
                '-' => TokenKind::Minus,
                '=' => TokenKind::Equal,
                ';' => TokenKind::Semicolon,
                '[' | ']' | ',' | ':' | '.' => TokenKind::Punctuation,
                '*' | '/' | '%' | '!' | '<' | '>' | '&' | '|' | '^' | '~' | '?' => {
                    TokenKind::Operator
                }
                _ => TokenKind::Unknown,
            }
        };
        Token::new(kind, Span::new(start, self.position))
    }

    // Scan a complete interpolated string. Quoted literals inside an interpolation
    // belong to the embedded expression and cannot terminate the enclosing string.
    fn string_end(&mut self) -> bool {
        let mut depth = 0usize;
        while let Some(ch) = self.advance() {
            match ch {
                '\\' if depth == 0 => {
                    self.advance();
                }
                '\'' if depth > 0 => {
                    // Let the character token consume any quote or brace it contains.
                    self.position -= 1;
                    if self.next_token().kind() != TokenKind::Character {
                        return false;
                    }
                }
                '"' if depth == 0 => return true,
                '"' if !self.string_end() => return false,
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                '/' if depth > 0 && self.peek() == Some('/') => {
                    let rest = &self.source[self.position..];
                    self.position += rest.find('\n').unwrap_or(rest.len());
                }
                '/' if depth > 0 && self.peek() == Some('*') => {
                    let Some(end) = self.source[self.position + 1..].find("*/") else {
                        self.position = self.source.len();
                        return false;
                    };
                    self.position += end + 3;
                }
                _ => {}
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Lexer;

    mod new_tests {
        use super::Lexer;

        #[test]
        fn create_lexer_with_args() {
            let lexer = Lexer::new("func main");

            assert_eq!(lexer.source(), "func main");
            assert_eq!(lexer.position(), 0);
        }
    }

    mod is_at_end_tests {
        use super::Lexer;
        #[test]
        fn returns_false_at_initial_position_when_source_is_not_empty() {
            let lexer = Lexer::new("func");
            assert!(!lexer.is_at_end());
        }
        #[test]
        fn returns_true_when_source_is_empty() {
            let lexer = Lexer::new("");
            assert!(lexer.is_at_end());
        }
    }

    mod peek_tests {
        use super::Lexer;

        #[test]
        fn returns_char_on_current_position() {
            let lexer = Lexer::new("func");

            assert_eq!(lexer.peek(), Some('f'));
        }

        #[test]
        fn returns_none_when_source_is_empty() {
            let lexer = Lexer::new("");

            assert_eq!(lexer.peek(), None);
        }

        #[test]
        fn does_not_advance_position() {
            let lexer = Lexer::new("func");

            lexer.peek();

            assert_eq!(lexer.position(), 0);
        }
    }

    mod advance_tests {
        use super::Lexer;

        #[test]
        fn return_current_character_and_advance_position() {
            let mut lexer = Lexer::new("func");
            let result = lexer.advance();

            assert_eq!(result, Some('f'));
            assert_eq!(lexer.position(), 1);
        }

        #[test]
        fn returns_none_when_source_is_empty() {
            let mut lexer = Lexer::new("");

            assert_eq!(lexer.advance(), None);
        }
    }

    mod skip_whitespace_tests {
        use super::Lexer;

        #[test]
        fn skip_whitespaces() {
            let mut lexer = Lexer::new("     func");

            lexer.skip_whitespace();

            assert_eq!(lexer.position(), 5);
            assert_eq!(lexer.peek(), Some('f'));
        }

        #[test]
        fn skip_common_whitespace_characters() {
            let mut lexer = Lexer::new(" \t\n\rfunc");

            lexer.skip_whitespace();

            assert_eq!(lexer.position(), 4);
            assert_eq!(lexer.peek(), Some('f'));
        }

        #[test]
        fn does_nothing_when_current_char_is_not_whitespace() {
            let mut lexer = Lexer::new("func");
            lexer.skip_whitespace();

            assert_eq!(lexer.position(), 0);
            assert_eq!(lexer.peek(), Some('f'));
        }
    }
    mod next_token_tests {
        use super::Lexer;
        use crate::lexer::token::TokenKind;
        use crate::source::span::Span;
        #[test]
        fn returns_plus_token() {
            let mut lexer = Lexer::new("+");
            let token = lexer.next_token();
            assert_eq!(token.kind(), TokenKind::Plus);
            assert_eq!(token.span(), Span::new(0, 1));
        }
        #[test]
        fn returns_end_of_file_for_empty_source() {
            let mut lexer = Lexer::new("");
            let token = lexer.next_token();
            assert_eq!(token.kind(), TokenKind::EndOfFile);
            assert_eq!(token.span(), Span::new(0, 0));
        }
        #[test]
        fn skips_whitespace_before_token() {
            let mut lexer = Lexer::new("   +");
            let token = lexer.next_token();
            assert_eq!(token.kind(), TokenKind::Plus);
            assert_eq!(token.span(), Span::new(3, 4));
        }
        #[test]
        fn returns_unknown_for_unrecognized_character() {
            let mut lexer = Lexer::new("@");
            let token = lexer.next_token();
            assert_eq!(token.kind(), TokenKind::Unknown);
            assert_eq!(token.span(), Span::new(0, 1));
        }

        #[test]
        fn returns_single_character_tokens() {
            let cases = [
                ("(", TokenKind::LeftParenthesis),
                (")", TokenKind::RightParenthesis),
                ("{", TokenKind::LeftBrace),
                ("}", TokenKind::RightBrace),
                ("+", TokenKind::Plus),
                ("-", TokenKind::Minus),
                ("=", TokenKind::Equal),
                (";", TokenKind::Semicolon),
            ];
            for (source, expected_kind) in cases {
                let mut lexer = Lexer::new(source);
                let token = lexer.next_token();
                assert_eq!(token.kind(), expected_kind);
                assert_eq!(token.span(), Span::new(0, 1));
            }
        }
    }
}
