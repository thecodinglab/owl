use crate::{error::Span, value::format_number};

#[derive(Debug, Clone)]
pub struct Program {
    pub body: Block,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        name: String,
        mutable: bool,
        value: Expr,
    },
    Fn {
        name: String,
        params: Vec<Param>,
        body: Block,
    },
    While {
        cond: Expr,
        body: Block,
    },
    Return {
        value: Option<Expr>,
    },
    Break,
    Continue,
    Expr {
        expr: Expr,
        semicolon: bool,
    },
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub mutable: bool,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    // constants
    Number(f64),
    Str(String),
    Bool(bool),
    Nil,
    // operations
    Unary(UnaryOp, Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
    Logical(LogicalOp, Box<Expr>, Box<Expr>),
    // vars
    Var(String),
    Borrow {
        mutable: bool,
        expr: Box<Expr>,
    },
    Deref(Box<Expr>),
    // TODO .., Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    If {
        cond: Box<Expr>,
        then_branch: Box<Block>,
        else_branch: Option<Box<Block>>,
    },
    Assign {
        op: Option<BinaryOp>,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Block(Box<Block>),
}

impl ExprKind {
    pub fn is_place(&self) -> bool {
        matches!(self, ExprKind::Var(_) | ExprKind::Deref(_))
    }
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy)]
pub enum UnaryOp {
    Neg,
    Not,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Neg => "-",
            UnaryOp::Not => "!",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Rem => "%",
            BinaryOp::Eq => "==",
            BinaryOp::Ne => "!=",
            BinaryOp::Lt => "<",
            BinaryOp::Le => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::Ge => ">=",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum LogicalOp {
    And,
    Or,
}

impl LogicalOp {
    pub fn symbol(self) -> &'static str {
        match self {
            LogicalOp::And => "and",
            LogicalOp::Or => "or",
        }
    }
}

struct Printer {
    out: String,
    indent: usize,
}

impl Printer {
    fn line(&mut self, text: &str) {
        for _ in 0..self.indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn expr(&mut self, expr: &Expr) -> String {
        match &expr.kind {
            ExprKind::Number(n) => format_number(*n),
            ExprKind::Str(s) => format!("{s:?}"),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Nil => "nil".to_string(),
            ExprKind::Var(name) => name.clone(),
            // ExprKind::Array(items) => {
            //     let items: Vec<_> = items.iter().map(|e| self.expr(e)).collect();
            //     format!("[{}]", items.join(", "))
            // }
            ExprKind::Unary(op, operand) => {
                format!("({}{})", op.symbol(), self.expr(operand))
            }
            ExprKind::Binary(op, lhs, rhs) => {
                format!("({} {} {})", self.expr(lhs), op.symbol(), self.expr(rhs))
            }
            ExprKind::Logical(op, lhs, rhs) => {
                format!("({} {} {})", self.expr(lhs), op.symbol(), self.expr(rhs))
            }
            ExprKind::Borrow { mutable, expr } => {
                format!(
                    "(&{}{})",
                    if *mutable { "mut " } else { "" },
                    self.expr(expr)
                )
            }
            ExprKind::Deref(inner) => format!("(*{})", self.expr(inner)),
            // ExprKind::Index(base, index) => format!("{}[{}]", self.expr(base), self.expr(index)),
            ExprKind::Call(callee, args) => {
                let args: Vec<_> = args.iter().map(|e| self.expr(e)).collect();
                format!("{}({})", self.expr(callee), args.join(", "))
            }
            _ => todo!(), // ExprKind::Assign { op, target, value } => {
                          //     let op = op.map_or("=".to_string(), |op| format!("{}=", op.symbol()));
                          //     format!("{} {op} {}", self.expr(target), self.expr(value))
                          // }
                          // ExprKind::If {
                          //     cond,
                          //     then_branch,
                          //     else_branch,
                          // } => {
                          //     let mut text = format!("if {} {}", self.expr(cond), self.block(then_branch));
                          //     if let Some(else_branch) = else_branch {
                          //         // Print `else if` chains the way they were written.
                          //         match else_branch.stmts.as_slice() {
                          //             [Stmt::Expr { expr, semi: false }]
                          //                 if matches!(expr.kind, ExprKind::If { .. }) =>
                          //             {
                          //                 write!(text, " else {}", self.expr(expr)).unwrap();
                          //             }
                          //             _ => write!(text, " else {}", self.block(else_branch)).unwrap(),
                          //         }
                          //     }
                          //     text
                          // }
                          // ExprKind::Block(block) => self.block(block),
                          // ExprKind::Closure(decl) => {
                          //     let mut text = String::new();
                          //     if decl.is_move {
                          //         text.push_str("move ");
                          //     }
                          //     write!(text, "|{}| ", params(&decl.params)).unwrap();
                          //     match decl.body.stmts.as_slice() {
                          //         [Stmt::Expr { expr, semi: false }] if decl.expr_body => {
                          //             text.push_str(&self.expr(expr))
                          //         }
                          //         _ => text.push_str(&self.block(&decl.body)),
                          //     }
                          //     text
                          // }
        }
    }
}
