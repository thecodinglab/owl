//! Grammar:
//!
//! ```text
//! program    := stmt* EOF
//! block      := "{" stmt* "}"
//! stmt       := "let" "mut"? IDENT "=" expr ";"
//!             | "fn" IDENT "(" params ")" block
//!             | "while" expr block
//!             | "return" expr? ";"?
//!             | "break" ";"?
//!             | "continue" ";"?
//!             | (if | block) ";"?
//!             | expr ";"?
//! params     := ("mut"? IDENT ("," "mut"? IDENT)* ","?)?
//!
//! expr       := assignment
//! assignment := binary (("=" | "+=" | "-=" | "*=" | "/=" | "%=") assignment)?
//! binary     := unary (INFIX unary)*
//! unary      := ("!" | "-" | "*" | "&" "mut"?) unary | postfix
//! postfix    := primary ("(" args ")" | "[" expr "]")*
//! args       := (expr ("," expr)* ","?)?
//! primary    := NUMBER | STRING | "true" | "false" | "nil" | IDENT
//!             | "(" expr ")" | if | block
//! if         := "if" expr block ("else" (if | block))?
//! ```

use crate::ast::{BinaryOp, Block, Expr, ExprKind, LogicalOp, Param, Program, Stmt, UnaryOp};
use crate::error::{Error, Span};
use crate::lexer::{Token, TokenKind, unescape};

const MAX_DEPTH: usize = 128;

type Result<T> = std::result::Result<T, Error>;
type Prec = u8;
const PREC_OR: Prec = 1;
const PREC_AND: Prec = 2;
const PREC_COMPARISON: Prec = 3;
const PREC_TERM: Prec = 4;
const PREC_FACTOR: Prec = 5;

#[derive(Debug, Clone, Copy)]
enum Infix {
    Binary(BinaryOp),
    Logical(LogicalOp),
}

fn infix(kind: TokenKind) -> Option<(Prec, Infix)> {
    Some(match kind {
        TokenKind::Or => (PREC_OR, Infix::Logical(LogicalOp::Or)),
        TokenKind::And => (PREC_AND, Infix::Logical(LogicalOp::And)),

        TokenKind::EqualEqual => (PREC_COMPARISON, Infix::Binary(BinaryOp::Eq)),
        TokenKind::BangEqual => (PREC_COMPARISON, Infix::Binary(BinaryOp::Ne)),
        TokenKind::Less => (PREC_COMPARISON, Infix::Binary(BinaryOp::Lt)),
        TokenKind::LessEqual => (PREC_COMPARISON, Infix::Binary(BinaryOp::Le)),
        TokenKind::Greater => (PREC_COMPARISON, Infix::Binary(BinaryOp::Gt)),
        TokenKind::GreaterEqual => (PREC_COMPARISON, Infix::Binary(BinaryOp::Ge)),

        TokenKind::Plus => (PREC_TERM, Infix::Binary(BinaryOp::Add)),
        TokenKind::Minus => (PREC_TERM, Infix::Binary(BinaryOp::Sub)),

        TokenKind::Star => (PREC_FACTOR, Infix::Binary(BinaryOp::Mul)),
        TokenKind::Slash => (PREC_FACTOR, Infix::Binary(BinaryOp::Div)),
        TokenKind::Percent => (PREC_FACTOR, Infix::Binary(BinaryOp::Rem)),

        _ => return None,
    })
}
#[derive(Debug, Default, Clone, Copy)]
struct Ctx {
    depth: usize,
    in_loop: bool,
    in_fn: bool,
}

pub struct Parser<'src> {
    tokens: Vec<Token<'src>>,
    pos: usize,
    ctx: Ctx,
}

impl<'src> Parser<'src> {
    pub fn new(tokens: Vec<Token<'src>>) -> Self {
        debug_assert!(tokens.last().is_some_and(|t| t.kind == TokenKind::Eof));
        Parser {
            tokens,
            pos: 0,
            ctx: Ctx::default(),
        }
    }

    pub fn parse(mut self) -> Result<Program> {
        self.program()
    }

    // cursor

    fn peek(&self) -> Token<'src> {
        self.tokens[self.pos]
    }

    fn peek_kind(&self) -> TokenKind {
        self.peek().kind
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.peek_kind() == kind
    }

    fn bump(&mut self) -> Token<'src> {
        let tok = self.peek();
        if tok.kind != TokenKind::Eof {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        let matches = self.at(kind);
        if matches {
            self.bump();
        }
        matches
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Result<Token<'src>> {
        if self.at(kind) {
            Ok(self.bump())
        } else {
            Err(self.error_expected(what))
        }
    }

    fn error_expected(&self, what: &str) -> Error {
        let found = self.peek();
        Error::parse(
            format!("expected {what}, found {}", found.describe()),
            found.span,
        )
    }

    // context

    fn scoped<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let saved = self.ctx;
        let res = f(self);
        self.ctx = saved;
        res
    }

    fn descend(&mut self) -> Result<()> {
        if self.ctx.depth >= MAX_DEPTH {
            return Err(Error::parse(
                "the code is nested too deeply",
                self.peek().span,
            ));
        }
        self.ctx.depth += 1;
        Ok(())
    }

    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scoped(|p| {
            p.descend()?;
            f(p)
        })
    }

    // helpers

    fn comma_list<T>(
        &mut self,
        close: TokenKind,
        close_desc: &str,
        mut item: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<(Vec<T>, Span)> {
        let mut items = Vec::new();
        while !self.at(close) {
            items.push(item(self)?);
            if !self.eat(TokenKind::Comma) {
                break;
            }
        }
        let close = self.expect(close, close_desc)?;
        Ok((items, close.span))
    }

    fn at_stmt_end(&self) -> bool {
        matches!(
            self.peek_kind(),
            TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
        )
    }

    fn end_of_stmt(&mut self) -> Result<bool> {
        if self.eat(TokenKind::Semicolon) {
            Ok(true)
        } else if self.at_stmt_end() {
            Ok(false)
        } else {
            Err(self.error_expected("`;`"))
        }
    }

    // expresssions

    fn expr(&mut self) -> Result<Expr> {
        self.nested(Self::assignment)
    }

    fn assignment(&mut self) -> Result<Expr> {
        let target = self.binary(PREC_OR)?;
        let op = match self.peek_kind() {
            TokenKind::Equal => None,
            TokenKind::PlusEqual => Some(BinaryOp::Add),
            TokenKind::MinusEqual => Some(BinaryOp::Sub),
            TokenKind::StarEqual => Some(BinaryOp::Mul),
            TokenKind::SlashEqual => Some(BinaryOp::Div),
            TokenKind::PercentEqual => Some(BinaryOp::Rem),
            _ => return Ok(target),
        };
        if !target.kind.is_place() {
            return Err(Error::parse(
                "invalid left-hand side of assignment",
                target.span,
            ));
        }
        self.bump();
        let value = self.nested(Self::assignment)?;
        Ok(Expr {
            span: Span::combine(target.span, value.span),
            kind: ExprKind::Assign {
                op,
                target: Box::new(target),
                value: Box::new(value),
            },
        })
    }

    fn binary(&mut self, min_prec: Prec) -> Result<Expr> {
        self.scoped(|p| {
            let mut lhs = p.unary()?;
            loop {
                let Some((prec, op)) = infix(p.peek_kind()).filter(|&(prec, _)| prec >= min_prec)
                else {
                    return Ok(lhs);
                };

                p.descend()?;
                p.bump();

                let rhs = p.binary(prec + 1)?;

                let span = Span::combine(lhs.span, rhs.span);
                let (lhs_box, rhs_box) = (Box::new(lhs), Box::new(rhs));
                let kind = match op {
                    Infix::Binary(op) => ExprKind::Binary(op, lhs_box, rhs_box),
                    Infix::Logical(op) => ExprKind::Logical(op, lhs_box, rhs_box),
                };
                lhs = Expr { kind, span };
            }
        })
    }

    fn unary(&mut self) -> Result<Expr> {
        if !matches!(
            self.peek_kind(),
            TokenKind::Bang | TokenKind::Minus | TokenKind::Amp | TokenKind::Star
        ) {
            return self.postfix();
        }
        let token = self.bump();
        let mutable = token.kind == TokenKind::Amp && self.eat(TokenKind::Mut);
        let operand = Box::new(self.nested(Self::unary)?);
        Ok(Expr {
            span: Span::combine(token.span, operand.span),
            kind: match token.kind {
                TokenKind::Bang => ExprKind::Unary(UnaryOp::Not, operand),
                TokenKind::Minus => ExprKind::Unary(UnaryOp::Neg, operand),
                TokenKind::Star => ExprKind::Deref(operand),
                TokenKind::Amp => ExprKind::Borrow {
                    mutable,
                    expr: operand,
                },
                _ => unreachable!("checked above"),
            },
        })
    }

    fn postfix(&mut self) -> Result<Expr> {
        self.scoped(|p| {
            let mut expr = p.primary()?;
            // TODO: array indexing
            while p.at(TokenKind::LParen) {
                p.descend()?;
                p.bump();
                let (args, close) = p.comma_list(TokenKind::RParen, "`)`", Self::expr)?;
                expr = Expr {
                    span: Span::combine(expr.span, close),
                    kind: ExprKind::Call(Box::new(expr), args),
                };
            }
            Ok(expr)
        })
    }

    fn primary(&mut self) -> Result<Expr> {
        let token = self.peek();
        let kind = match token.kind {
            TokenKind::Number => ExprKind::Number(
                token
                    .src
                    .parse()
                    .expect("lexer produced illegal number token"),
            ),
            TokenKind::Str => ExprKind::Str(unescape(token.src)),
            TokenKind::True => ExprKind::Bool(true),
            TokenKind::False => ExprKind::Bool(false),
            TokenKind::Nil => ExprKind::Nil,
            TokenKind::Ident => ExprKind::Var(token.src.into()),

            TokenKind::LParen => return self.paren_expr(),
            TokenKind::If => return self.if_expr(),
            TokenKind::LBrace => return self.block_expr(),

            _ => return Err(self.error_expected("expression")),
        };
        self.bump();
        Ok(Expr {
            kind,
            span: token.span,
        })
    }

    fn paren_expr(&mut self) -> Result<Expr> {
        let open = self.expect(TokenKind::LParen, "`(`")?;
        let inner = self.expr()?;
        let close = self.expect(TokenKind::RParen, "`)`")?;
        Ok(Expr {
            kind: inner.kind,
            span: Span::combine(open.span, close.span),
        })
    }

    fn block_expr(&mut self) -> Result<Expr> {
        let block = self.block()?;
        Ok(Expr {
            span: block.span,
            kind: ExprKind::Block(Box::new(block)),
        })
    }

    fn if_expr(&mut self) -> Result<Expr> {
        let keyword = self.expect(TokenKind::If, "`if`")?;
        let cond = self.expr()?;
        let then_branch = self.block()?;

        let else_branch = if !self.eat(TokenKind::Else) {
            None
        } else if self.at(TokenKind::If) {
            let expr = self.nested(Self::if_expr)?;
            Some(Block {
                span: expr.span,
                stmts: vec![Stmt::Expr {
                    expr,
                    semicolon: false,
                }],
            })
        } else {
            Some(self.block()?)
        };

        let end = else_branch.as_ref().map_or(then_branch.span, |b| b.span);
        Ok(Expr {
            span: Span::combine(keyword.span, end),
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_branch: Box::new(then_branch),
                else_branch: else_branch.map(Box::new),
            },
        })
    }

    // statements

    fn stmt(&mut self) -> Result<Option<Stmt>> {
        let stmt = match self.peek_kind() {
            TokenKind::Semicolon => {
                self.bump();
                return Ok(None);
            }
            TokenKind::Let => self.let_stmt()?,
            TokenKind::Fn => self.fn_decl()?,
            TokenKind::While => self.while_stmt()?,
            TokenKind::Return => self.return_stmt()?,
            TokenKind::Break | TokenKind::Continue => self.loop_control()?,

            TokenKind::If | TokenKind::LBrace => {
                let expr = if self.at(TokenKind::If) {
                    self.if_expr()?
                } else {
                    self.block_expr()?
                };
                let semicolon = self.eat(TokenKind::Semicolon);
                Stmt::Expr { expr, semicolon }
            }

            _ => {
                let expr = self.expr()?;
                let semicolon = self.end_of_stmt()?;
                Stmt::Expr { expr, semicolon }
            }
        };
        Ok(Some(stmt))
    }

    fn let_stmt(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Let, "`let`")?;
        let mutable = self.eat(TokenKind::Mut);
        let name = self.expect(TokenKind::Ident, "identifier")?;
        self.expect(TokenKind::Equal, "`=`")?;
        let value = self.expr()?;
        self.expect(TokenKind::Semicolon, "`;`")?;
        Ok(Stmt::Let {
            name: name.src.into(),
            mutable,
            value,
        })
    }

    fn fn_decl(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Fn, "`fn`")?;
        let name = self.expect(TokenKind::Ident, "function name")?;
        let params = self.params()?;
        let body = self.scoped(|p| {
            p.ctx.in_fn = true;
            p.ctx.in_loop = false;
            p.block()
        })?;
        Ok(Stmt::Fn {
            name: name.src.into(),
            params,
            body,
        })
    }

    fn params(&mut self) -> Result<Vec<Param>> {
        self.expect(TokenKind::LParen, "`(`")?;
        let mut seen: Vec<&str> = Vec::new();
        let (params, _) = self.comma_list(TokenKind::RParen, "`)`", |p| {
            let mutable = p.eat(TokenKind::Mut);
            let name = p.expect(TokenKind::Ident, "parameter name")?;
            if seen.contains(&name.src) {
                return Err(Error::parse(
                    format!(
                        "identifier `{}` is bound more than once in this parameter list",
                        name.src
                    ),
                    name.span,
                ));
            }
            seen.push(name.src);
            Ok(Param {
                name: name.src.into(),
                mutable,
            })
        })?;
        Ok(params)
    }

    fn while_stmt(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::While, "`while`")?;
        let cond = self.expr()?;
        let body = self.scoped(|p| {
            p.ctx.in_loop = true;
            p.block()
        })?;
        Ok(Stmt::While { cond, body })
    }

    fn return_stmt(&mut self) -> Result<Stmt> {
        let keyword = self.expect(TokenKind::Return, "`return`")?;
        if !self.ctx.in_fn {
            return Err(Error::parse("`return` outside of a function", keyword.span));
        }
        let value = if self.at_stmt_end() {
            None
        } else {
            Some(self.expr()?)
        };
        self.end_of_stmt()?;
        Ok(Stmt::Return { value })
    }

    fn loop_control(&mut self) -> Result<Stmt> {
        let keyword = self.bump();
        if !self.ctx.in_loop {
            return Err(Error::parse(
                format!("`{}` outside of a loop", keyword.src),
                keyword.span,
            ));
        }
        self.end_of_stmt()?;
        Ok(match keyword.kind {
            TokenKind::Break => Stmt::Break,
            TokenKind::Continue => Stmt::Continue,
            _ => unreachable!("caller checked for `break` / `continue`"),
        })
    }

    fn stmts_until(&mut self, end: TokenKind) -> Result<Vec<Stmt>> {
        let mut stmts = Vec::new();
        while !self.at(end) && !self.at(TokenKind::Eof) {
            stmts.extend(self.stmt()?);
        }
        Ok(stmts)
    }

    fn block(&mut self) -> Result<Block> {
        self.nested(|p| {
            let open = p.expect(TokenKind::LBrace, "`{`")?;
            let stmts = p.stmts_until(TokenKind::RBrace)?;
            let close = p.expect(TokenKind::RBrace, "`}`")?;
            Ok(Block {
                stmts,
                span: Span::combine(open.span, close.span),
            })
        })
    }

    fn program(&mut self) -> Result<Program> {
        let start = self.peek().span;
        let stmts = self.stmts_until(TokenKind::Eof)?;
        let end = self.peek().span;
        Ok(Program {
            body: Block {
                stmts,
                span: Span::combine(start, end),
            },
        })
    }
}
