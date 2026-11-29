use crate::lexer::{lexer::Lexer, token::TokenKind};

/// Preserve literal/comment bytes and source line breaks that delimit an argumentless return.
pub fn format(source: &str) -> Result<String, String> {
    crate::parser::parse(source)?;
    let mut lexer = Lexer::new(source);
    let mut pieces = Vec::new();
    let mut end = 0usize;
    loop {
        let token = lexer.next_token();
        let start = token.span().start();
        while end < start {
            let gap = &source[end..start];
            if gap.starts_with("//") || gap.starts_with("/*") {
                let len = if gap.starts_with("//") {
                    gap.find('\n').unwrap_or(gap.len())
                } else {
                    gap[2..].find("*/").ok_or("unterminated block comment")? + 4
                };
                pieces.push((&source[end..end + len], end, end + len));
                end += len;
            } else {
                let ch = gap.chars().next().unwrap();
                if !ch.is_whitespace() {
                    return Err("unexpected input between tokens while formatting".into());
                }
                end += ch.len_utf8();
            }
        }
        if token.kind() == TokenKind::EndOfFile {
            break;
        }
        end = token.span().end();
        pieces.push((&source[start..end], start, end));
    }
    let mut out = String::new();
    let mut depth = 0usize;
    let mut prev = "";
    let mut prev_end = 0;
    let mut unary = false;
    for (word, start, end) in pieces {
        let gap = &source[prev_end..start];
        let comment = word.starts_with("//") || word.starts_with("/*");
        if matches!(word, "}" | ")" | "]") {
            depth = depth.saturating_sub(1);
        }
        let newlines = gap.bytes().filter(|b| *b == b'\n').count();
        let split = newlines > 0
            || (prev == "{" && word != "}")
            || (word == "}" && prev != "{")
            || (prev == ";" && !comment)
            || (prev == "}"
                && matches!(
                    word,
                    "func" | "class" | "let" | "const" | "export" | "interface" | "return"
                ));
        if !out.is_empty() {
            if split {
                out.push('\n');
                if newlines > 1 {
                    out.push('\n');
                }
                out.extend(std::iter::repeat_n(' ', depth * 4));
            } else {
                let space = if comment || prev.starts_with("/*") {
                    true
                } else if (word == "{" && gap.is_empty() && prev.starts_with(char::is_uppercase))
                    || matches!(word, "," | ";" | ":" | ")" | "]" | "." | "?." | "::" | "?")
                    || matches!(prev, "(" | "[" | "." | "?." | "::" | "@" | "...")
                {
                    false
                } else if word == "(" {
                    matches!(
                        prev,
                        "if" | "while" | "match" | "return" | "=" | "->" | "=>"
                    )
                } else if word == "[" {
                    !gap.is_empty() && prev != "[" || matches!(prev, "=" | "return" | "," | ":")
                } else if word == "}" && prev == "{" {
                    false
                } else if matches!(word, "<" | ">" | ">>") || matches!(prev, "<" | ">" | ">>") {
                    !gap.is_empty()
                } else {
                    !unary
                };
                // Preserve a token boundary when removing the gap would create a different operator.
                let merged = !space
                    && !gap.is_empty()
                    && prev.chars().last().is_some_and(|c| !c.is_alphanumeric())
                    && {
                        let joined = format!("{prev}{word}");
                        Lexer::new(&joined).next_token().span().end() != prev.len()
                    };
                if space || merged {
                    out.push(' ');
                }
            }
        }
        out.push_str(word);
        unary = matches!(word, "!" | "~" | "+" | "-")
            && (prev.is_empty()
                || matches!(
                    prev,
                    "(" | "["
                        | "{"
                        | ","
                        | "="
                        | "return"
                        | "=>"
                        | "+"
                        | "-"
                        | "*"
                        | "/"
                        | "&&"
                        | "||"
                ));
        if matches!(word, "{" | "(" | "[") {
            depth += 1;
        }
        prev = word;
        prev_end = end;
    }
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}
