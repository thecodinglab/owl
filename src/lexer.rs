use std::{fmt, iter::FusedIterator};

use crate::error::{Error, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    // literals
    Number,
    Str,
    Ident,

    // parenthesis
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,

    // punctuation
    Semicolon,
    Comma,

    // operators
    Plus,
    PlusEqual,
    Minus,
    MinusEqual,
    Star,
    StarEqual,
    Slash,
    SlashEqual,
    Percent,
    PercentEqual,
    Bang,
    BangEqual,
    Equal,
    EqualEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Amp,

    // keywords
    Let,
    Mut,

    Fn,
    Return,

    If,
    Else,
    While,
    Break,
    Continue,

    True,
    False,
    Nil,

    And,
    Or,

    // other
    Eof,
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&format!("{self:?}"))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Token<'src> {
    pub kind: TokenKind,
    pub src: &'src str,
    pub span: Span,
}

impl Token<'_> {
    pub fn describe(&self) -> String {
        match self.kind {
            TokenKind::Eof => "end of input".to_string(),
            TokenKind::Ident => format!("identifier `{}`", self.src),
            TokenKind::Number => format!("number `{}`", self.src),
            TokenKind::Str => format!("string {}", self.src),
            _ if keyword(self.src).is_some() => format!("keyword `{}`", self.src),
            _ => format!("`{}`", self.src),
        }
    }
}

impl fmt::Display for Token<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:>5}  {:<12} {}", self.span.start, self.kind, self.src)
    }
}

#[derive(Debug)]
pub struct Lexer<'src> {
    src: &'src str,
    pos: usize,
    done: bool,
}

impl<'src> Lexer<'src> {
    pub fn new(src: &'src str) -> Self {
        Lexer {
            src,
            pos: 0,
            done: false,
        }
    }

    // cursor

    fn rest(&self) -> &'src str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_nth(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, expected: char) -> bool {
        let matches = self.peek() == Some(expected);
        if matches {
            self.pos += expected.len_utf8();
        }
        matches
    }

    fn eat_str(&mut self, expected: &str) -> bool {
        let matches = self.rest().starts_with(expected);
        if matches {
            self.pos += expected.len();
        }
        matches
    }

    fn eat_while(&mut self, pred: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&pred) {
            self.bump();
        }
    }

    fn span(&self, start: usize) -> Span {
        Span::new(start, self.pos)
    }

    fn token(&self, kind: TokenKind, start: usize) -> Token<'src> {
        Token {
            kind,
            src: &self.src[start..self.pos],
            span: self.span(start),
        }
    }

    // tokens

    fn next_token(&mut self) -> Result<Token<'src>, Error> {
        let start = self.pos;
        let Some(c) = self.bump() else {
            return Ok(self.token(TokenKind::Eof, start));
        };

        let kind = match c {
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            ';' => TokenKind::Semicolon,
            ',' => TokenKind::Comma,
            '&' => TokenKind::Amp,

            '+' => self.with_equal(TokenKind::PlusEqual, TokenKind::Plus),
            '-' => self.with_equal(TokenKind::MinusEqual, TokenKind::Minus),
            '*' => self.with_equal(TokenKind::StarEqual, TokenKind::Star),
            '/' => self.with_equal(TokenKind::SlashEqual, TokenKind::Slash),
            '%' => self.with_equal(TokenKind::PercentEqual, TokenKind::Percent),
            '!' => self.with_equal(TokenKind::BangEqual, TokenKind::Bang),
            '=' => self.with_equal(TokenKind::EqualEqual, TokenKind::Equal),
            '<' => self.with_equal(TokenKind::LessEqual, TokenKind::Less),
            '>' => self.with_equal(TokenKind::GreaterEqual, TokenKind::Greater),

            '"' => self.string(start)?,
            c if c.is_ascii_digit() => self.number(),
            c if is_ident_start(c) => self.ident(start),

            c => {
                return Err(Error::lex(
                    format!("unexpected character `{c}`"),
                    self.span(start),
                ));
            }
        };

        Ok(self.token(kind, start))
    }

    fn with_equal(&mut self, with: TokenKind, without: TokenKind) -> TokenKind {
        if self.eat('=') { with } else { without }
    }

    fn number(&mut self) -> TokenKind {
        self.eat_while(|c| c.is_ascii_digit());

        if self.peek() == Some('.') && self.peek_nth(1).is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
            self.eat_while(|c| c.is_ascii_digit());
        }

        TokenKind::Number
    }

    fn ident(&mut self, start: usize) -> TokenKind {
        self.eat_while(is_ident_continue);
        keyword(&self.src[start..self.pos]).unwrap_or(TokenKind::Ident)
    }

    fn string(&mut self, start: usize) -> Result<TokenKind, Error> {
        loop {
            let escape_start = self.pos;
            match self.bump() {
                None => return Err(Error::lex("unterminated string literal", self.span(start))),
                Some('"') => return Ok(TokenKind::Str),
                Some('\\') => {
                    if let Some(c) = self.bump()
                        && escape(c).is_none()
                    {
                        return Err(Error::lex(
                            format!("unknown escape character: `\\{c}`"),
                            self.span(escape_start),
                        ));
                    }
                }
                Some(_) => {}
            }
        }
    }

    fn skip_trivia(&mut self) -> Result<(), Error> {
        loop {
            self.eat_while(char::is_whitespace);
            if self.rest().starts_with("//") {
                self.eat_while(|c| c != '\n');
            } else if self.rest().starts_with("/*") {
                self.block_comment()?;
            } else {
                return Ok(());
            }
        }
    }

    fn block_comment(&mut self) -> Result<(), Error> {
        let start = self.pos;
        let mut depth = 0usize;
        loop {
            if self.eat_str("/*") {
                depth += 1;
            } else if self.eat_str("*/") {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            } else if self.bump().is_none() {
                return Err(Error::lex("unterminated block comment", self.span(start)));
            }
        }
    }
}

impl<'src> Iterator for Lexer<'src> {
    type Item = Result<Token<'src>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }

        let res = self.skip_trivia().and_then(|()| self.next_token());
        self.done = res.as_ref().map_or(true, |t| t.kind == TokenKind::Eof);
        Some(res)
    }
}

impl FusedIterator for Lexer<'_> {}

pub fn unescape(literal: &str) -> String {
    let inner = literal
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .expect("not a string literal");

    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let escaped = chars.next().and_then(escape);
            out.push(escaped.expect("lexer produced invalid escape sequence"));
        } else {
            out.push(c);
        }
    }
    out
}

fn escape(c: char) -> Option<char> {
    Some(match c {
        't' => '\t',
        'n' => '\n',
        'r' => '\r',
        '\\' => '\\',
        '\"' => '"',
        '\'' => '\'',
        '0' => '\0',
        _ => return None,
    })
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn keyword(ident: &str) -> Option<TokenKind> {
    Some(match ident {
        "let" => TokenKind::Let,
        "mut" => TokenKind::Mut,

        "fn" => TokenKind::Fn,
        "return" => TokenKind::Return,

        "if" => TokenKind::If,
        "else" => TokenKind::Else,
        "while" => TokenKind::While,
        "break" => TokenKind::Break,
        "continue" => TokenKind::Continue,

        "true" => TokenKind::True,
        "false" => TokenKind::False,
        "nil" => TokenKind::Nil,

        "and" => TokenKind::And,
        "or" => TokenKind::Or,

        _ => return None,
    })
}
