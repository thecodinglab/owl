use std::fmt;

#[derive(Debug, Clone, Copy)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    pub fn combine(a: Span, b: Span) -> Span {
        Span::new(a.start.min(b.start), a.end.max(b.end))
    }
}

#[derive(Debug)]
pub enum ErrorKind {
    Lex,
    Parse,
    Runtime,
}

#[derive(Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    pub span: Span,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>, span: Span) -> Self {
        Error {
            kind,
            message: message.into(),
            span,
        }
    }

    pub fn lex(message: impl Into<String>, span: Span) -> Self {
        Error::new(ErrorKind::Lex, message, span)
    }

    pub fn parse(message: impl Into<String>, span: Span) -> Self {
        Error::new(ErrorKind::Parse, message, span)
    }

    pub fn runtime(message: impl Into<String>, span: Span) -> Self {
        Error::new(ErrorKind::Runtime, message, span)
    }
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ErrorKind::Lex | ErrorKind::Parse => "syntax error",
            ErrorKind::Runtime => "runtime error",
        })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

impl std::error::Error for Error {}

impl Error {
    pub fn render(&self, path: &str, src: &str) -> String {
        let (start, end) = self.clamped_span(src);
        let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[start..].find('\n').map_or(src.len(), |i| start + i);
        let line_no = src[..start].matches('\n').count() + 1;

        let indent = src[line_start..start].len() - src[line_start..start].trim_start().len();
        let code_start = line_start + indent;
        let code = src[code_start..line_end].trim_end();

        let pad: String = src[code_start..start]
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        let width = src[start..end.min(line_end)].chars().count().max(1);

        format!(
            "{kind} in {path}, line {line_no}:\
             \n    {code}\n    {pad}{marker} {message}\n",
            kind = self.kind,
            marker = "^".repeat(width),
            message = self.message,
        )
    }

    fn clamped_span(&self, src: &str) -> (usize, usize) {
        let floor = |mut i: usize| {
            i = i.min(src.len());
            while !src.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let start = floor(self.span.start);
        let end = floor(self.span.end).max(start);
        if start == end && src[start..].trim().is_empty() {
            let trimmed = src.trim_end().len();
            return (trimmed, trimmed);
        }
        (start, end)
    }
}
