use std::{
    cell::{Ref, RefCell},
    collections::HashMap,
    ops::Deref,
    rc::{Rc, Weak},
};

use crate::{
    ast::{BinaryOp, Block, Expr, ExprKind, LogicalOp, Param, Program, Stmt, UnaryOp},
    error::{Error, Span},
    value::Value,
};

const MAX_CALL_DEPTH: usize = 200;

// storage

struct Slot {
    name: String,
    mutable: bool,
    value: RefCell<Option<Value>>,
}

impl Slot {
    fn new(name: &str, mutable: bool, value: Value) -> Rc<Slot> {
        Rc::new(Slot {
            name: name.into(),
            mutable,
            value: RefCell::new(Some(value)),
        })
    }
}

struct Function {
    name: String,
    params: Vec<Param>,
    body: Block,
    scope: Weak<Scope>,
}

struct Scope {
    functions: HashMap<String, Rc<Function>>,
    parent: Option<Rc<Scope>>,
}

impl Scope {
    fn root() -> Rc<Scope> {
        Rc::new(Scope {
            functions: HashMap::new(),
            parent: None,
        })
    }

    fn enter(parent: &Rc<Scope>, block: &Block) -> Result<Rc<Scope>, Error> {
        Ok(Rc::new_cyclic(|this| {
            let functions = block
                .stmts
                .iter()
                .filter_map(|stmt| match stmt {
                    Stmt::Fn { name, params, body } => Some((
                        name.clone(),
                        Rc::new(Function {
                            name: name.clone(),
                            params: params.clone(),
                            body: body.clone(),
                            scope: this.clone(),
                        }),
                    )),
                    _ => None,
                })
                .collect();
            Scope {
                functions,
                parent: Some(parent.clone()),
            }
        }))
    }

    fn lookup(&self, name: &str) -> Option<Rc<Function>> {
        let mut scope = self;
        loop {
            if let Some(function) = scope.functions.get(name) {
                return Some(function.clone());
            }
            scope = scope.parent.as_deref()?;
        }
    }
}

struct Frame {
    slots: Vec<Rc<Slot>>,
    scope: Rc<Scope>,
}

// control flow

enum Flow {
    Error(Error),
    Return(Value),
    Break,
    Continue,
}

impl From<Error> for Flow {
    fn from(error: Error) -> Self {
        Flow::Error(error)
    }
}

type Eval<T> = Result<T, Flow>;

enum Operand {
    Temporary(Value),
    Place(Rc<Slot>),
}

enum OperandRef<'a> {
    Temporary(&'a Value),
    Place(Ref<'a, Value>),
}

impl Operand {
    fn get(&self, span: Span) -> Result<OperandRef<'_>, Error> {
        match self {
            Operand::Temporary(value) => Ok(OperandRef::Temporary(value)),
            Operand::Place(slot) => Ref::filter_map(slot.value.borrow(), Option::as_ref)
                .map(OperandRef::Place)
                .map_err(|_| moved(&slot.name, span)),
        }
    }
}

impl Deref for OperandRef<'_> {
    type Target = Value;

    fn deref(&self) -> &Value {
        match self {
            OperandRef::Temporary(value) => value,
            OperandRef::Place(value) => value,
        }
    }
}

// interpreter

pub struct Interpreter {
    frames: Vec<Frame>,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    pub fn new() -> Self {
        Interpreter {
            frames: vec![Frame {
                slots: Vec::new(),
                scope: Scope::root(),
            }],
        }
    }

    pub fn run(&mut self, program: &Program) -> Result<Value, Error> {
        let block = &program.body;
        let scope = Scope::enter(&self.frame().scope, block)?;
        self.frame_mut().scope = scope;
        self.exec_block_body(block)
            .map_err(|flow| escaped(flow, "the top level", block.span))
    }

    // frames

    fn frame(&self) -> &Frame {
        self.frames.last().expect("there is always a frame")
    }

    fn frame_mut(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("there is always a frame")
    }

    fn lookup_local(&self, name: &str) -> Option<Rc<Slot>> {
        self.frame()
            .slots
            .iter()
            .rev()
            .find(|slot| slot.name == name)
            .cloned()
    }

    // statements

    fn exec_block(&mut self, block: &Block) -> Eval<Value> {
        let mark = self.frame().slots.len();
        let outer = self.frame().scope.clone();
        let inner = Scope::enter(&outer, block)?;
        self.frame_mut().scope = inner;

        let result = self.exec_block_body(block);

        let frame = self.frame_mut();
        frame.slots.truncate(mark);
        frame.scope = outer;
        result
    }

    fn exec_block_body(&mut self, block: &Block) -> Eval<Value> {
        let mut tail = Value::Nil;
        for stmt in &block.stmts {
            tail = self.exec_stmt(stmt)?.unwrap_or(Value::Nil);
        }
        Ok(tail)
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Eval<Option<Value>> {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                value,
            } => self.exec_let(name, *mutable, value).map(|_| None),
            Stmt::Fn { .. } => Ok(None),
            Stmt::While { cond, body } => self.exec_while(cond, body).map(|_| None),
            Stmt::Return { value } => {
                let value = match value {
                    Some(value) => self.eval(value)?,
                    None => Value::Nil,
                };
                Err(Flow::Return(value))
            }
            Stmt::Break => Err(Flow::Break),
            Stmt::Continue => Err(Flow::Continue),
            Stmt::Expr { expr, semicolon } => {
                let value = self.eval(expr)?;
                Ok((!semicolon).then_some(value))
            }
        }
    }

    fn exec_let(&mut self, name: &str, mutable: bool, value: &Expr) -> Eval<()> {
        let value = self.eval(value)?;
        let slot = Slot::new(name, mutable, value);
        self.frame_mut().slots.push(slot);
        Ok(())
    }

    fn exec_while(&mut self, cond: &Expr, body: &Block) -> Eval<()> {
        while self.eval_condition(cond)? {
            match self.exec_block(body) {
                Ok(_) | Err(Flow::Continue) => {}
                Err(Flow::Break) => break,
                Err(flow) => return Err(flow),
            }
        }
        Ok(())
    }

    // expressions

    fn eval(&mut self, expr: &Expr) -> Eval<Value> {
        match &expr.kind {
            ExprKind::Nil => Ok(Value::Nil),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Number(n) => Ok(Value::Number(*n)),
            ExprKind::Str(s) => Ok(Value::Str(s.clone())),

            ExprKind::Unary(op, operand) => self.eval_unary(*op, operand, expr.span),
            ExprKind::Binary(op, lhs, rhs) => self.eval_binary(*op, lhs, rhs, expr.span),
            ExprKind::Logical(op, lhs, rhs) => self.eval_logical(*op, lhs, rhs),

            ExprKind::Var(_) => self.eval_var(expr),
            ExprKind::Call(callee, args) => self.eval_call(callee, args, expr.span),

            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.eval_if(cond, then_branch, else_branch.as_deref()),

            ExprKind::Assign { op, target, value } => {
                self.eval_assign(*op, target, value, expr.span)
            }

            ExprKind::Block(block) => self.exec_block(block),
        }
    }

    fn eval_unary(&mut self, op: UnaryOp, operand: &Expr, span: Span) -> Eval<Value> {
        let value = self.eval(operand)?;
        Ok(unary(op, &value, span)?)
    }

    fn eval_binary(&mut self, op: BinaryOp, lhs: &Expr, rhs: &Expr, span: Span) -> Eval<Value> {
        match op {
            BinaryOp::Eq
            | BinaryOp::Ne
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge => {
                let a = self.eval_operand(lhs)?;
                let b = self.eval_operand(rhs)?;
                Ok(compare(op, &*a.get(lhs.span)?, &*b.get(rhs.span)?, span)?)
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                let a = self.eval(lhs)?;
                let b = self.eval_operand(rhs)?;
                Ok(arithmetic(op, &a, &*b.get(rhs.span)?, span)?)
            }
        }
    }

    fn eval_logical(&mut self, op: LogicalOp, lhs: &Expr, rhs: &Expr) -> Eval<Value> {
        let a = self.eval_condition(lhs)?;
        match (op, a) {
            (LogicalOp::And, false) => Ok(Value::Bool(false)),
            (LogicalOp::Or, true) => Ok(Value::Bool(true)),
            _ => Ok(Value::Bool(self.eval_condition(rhs)?)),
        }
    }

    fn eval_if(
        &mut self,
        cond: &Expr,
        then_branch: &Block,
        else_branch: Option<&Block>,
    ) -> Eval<Value> {
        if self.eval_condition(cond)? {
            self.exec_block(then_branch)
        } else if let Some(else_branch) = else_branch {
            self.exec_block(else_branch)
        } else {
            Ok(Value::Nil)
        }
    }

    fn eval_condition(&mut self, cond: &Expr) -> Eval<bool> {
        let value = self.eval(cond)?;
        Ok(expect_bool(&value, cond.span)?)
    }

    fn eval_assign(
        &mut self,
        op: Option<BinaryOp>,
        target: &Expr,
        value: &Expr,
        span: Span,
    ) -> Eval<Value> {
        let value = self.eval(value)?;
        let slot = self.resolve_slot(target)?;
        if !slot.mutable {
            return Err(Error::runtime(
                format!("cannot assign twice to immutable variable `{}`", slot.name),
                span,
            )
            .into());
        }
        let new = match op {
            None => value,
            Some(op) => {
                let current = Operand::Place(slot.clone());
                arithmetic(op, &*current.get(target.span)?, &value, span)?
            }
        };
        // Assigning to a moved-from variable is allowed and re-initializes it.
        *slot.value.borrow_mut() = Some(new);
        Ok(Value::Nil)
    }

    // calls

    fn eval_call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> Eval<Value> {
        let function = self.resolve_function(callee)?;
        if args.len() != function.params.len() {
            return Err(Error::runtime(
                format!(
                    "function `{}` takes {} but {} {} supplied",
                    function.name,
                    plural(function.params.len(), "argument"),
                    plural(args.len(), "argument"),
                    if args.len() == 1 { "was" } else { "were" },
                ),
                span,
            )
            .into());
        }
        let args = self.eval_args(args)?;
        self.call_function(&function, args, span)
    }

    fn eval_args(&mut self, args: &[Expr]) -> Eval<Vec<Value>> {
        args.iter().map(|expr| self.eval(expr)).collect()
    }

    fn resolve_function(&self, callee: &Expr) -> Result<Rc<Function>, Error> {
        let ExprKind::Var(name) = &callee.kind else {
            return Err(Error::runtime(
                "expected function, found expression",
                callee.span,
            ));
        };
        if let Some(slot) = self.lookup_local(name) {
            let found = slot
                .value
                .borrow()
                .as_ref()
                .map_or("moved value", Value::type_name);
            return Err(Error::runtime(
                format!("expected function, found {found} `{name}`"),
                callee.span,
            ));
        }
        self.frame().scope.lookup(name).ok_or_else(|| {
            Error::runtime(
                format!("cannot find function `{name}` in this scope"),
                callee.span,
            )
        })
    }

    fn call_function(&mut self, function: &Function, args: Vec<Value>, span: Span) -> Eval<Value> {
        if self.frames.len() >= MAX_CALL_DEPTH {
            return Err(Error::runtime(
                format!("stack overflow while calling `{}`", function.name),
                span,
            )
            .into());
        }

        let scope = function
            .scope
            .upgrade()
            .expect("a function's scope outlives every call to it");
        let slots = function
            .params
            .iter()
            .zip(args)
            .map(|(param, value)| Slot::new(&param.name, param.mutable, value))
            .collect();
        self.frames.push(Frame { slots, scope });
        let result = self.exec_block(&function.body);
        self.frames.pop();

        match result {
            Ok(value) | Err(Flow::Return(value)) => Ok(value),
            Err(flow) => Err(escaped(flow, "a function body", function.body.span).into()),
        }
    }

    // variables

    fn eval_var(&mut self, expr: &Expr) -> Eval<Value> {
        let slot = self.resolve_slot(expr)?;
        let mut cell = slot.value.borrow_mut();
        let value = cell.take().ok_or_else(|| moved(&slot.name, expr.span))?;
        if value.is_copy() {
            *cell = Some(value.clone());
        }
        Ok(value)
    }

    fn eval_operand(&mut self, expr: &Expr) -> Eval<Operand> {
        match expr.kind {
            ExprKind::Var(_) => Ok(Operand::Place(self.resolve_slot(expr)?)),
            _ => Ok(Operand::Temporary(self.eval(expr)?)),
        }
    }

    fn resolve_slot(&self, expr: &Expr) -> Result<Rc<Slot>, Error> {
        let ExprKind::Var(name) = &expr.kind else {
            return Err(Error::runtime("expected a variable", expr.span));
        };
        self.lookup_local(name).ok_or_else(|| {
            let message = if self.frame().scope.lookup(name).is_some() {
                format!("`{name}` is a function and cannot be used as a value")
            } else {
                format!("cannot find value `{name}` in this scope")
            };
            Error::runtime(message, expr.span)
        })
    }
}

fn moved(name: &str, span: Span) -> Error {
    Error::runtime(format!("use of moved value: `{name}`"), span)
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn escaped(flow: Flow, place: &str, span: Span) -> Error {
    let what = match flow {
        Flow::Error(error) => return error,
        Flow::Return(_) => "`return`",
        Flow::Break => "`break`",
        Flow::Continue => "`continue`",
    };
    Error::runtime(format!("{what} escaped {place}"), span)
}

fn unary(op: UnaryOp, value: &Value, span: Span) -> Result<Value, Error> {
    match (op, value) {
        (UnaryOp::Neg, Value::Number(n)) => Ok(Value::Number(-n)),
        (UnaryOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
        (op, other) => Err(Error::runtime(
            format!(
                "cannot apply unary operator `{}` to type `{}`",
                op.symbol(),
                other.type_name()
            ),
            span,
        )),
    }
}

fn arithmetic(op: BinaryOp, a: &Value, b: &Value, span: Span) -> Result<Value, Error> {
    match (op, a, b) {
        (BinaryOp::Add, Value::Number(x), Value::Number(y)) => Ok(Value::Number(x + y)),
        (BinaryOp::Add, Value::Str(x), Value::Str(y)) => Ok(Value::Str(format!("{x}{y}"))),
        (BinaryOp::Sub, Value::Number(x), Value::Number(y)) => Ok(Value::Number(x - y)),
        (BinaryOp::Mul, Value::Number(x), Value::Number(y)) => Ok(Value::Number(x * y)),
        (BinaryOp::Div, Value::Number(_), Value::Number(y)) if *y == 0.0 => {
            Err(Error::runtime("attempt to divide by zero", span))
        }
        (BinaryOp::Div, Value::Number(x), Value::Number(y)) => Ok(Value::Number(x / y)),
        (BinaryOp::Rem, Value::Number(_), Value::Number(y)) if *y == 0.0 => Err(Error::runtime(
            "attempt to calculate the remainder with a divisor of zero",
            span,
        )),
        (BinaryOp::Rem, Value::Number(x), Value::Number(y)) => Ok(Value::Number(x % y)),

        (op, x, y) => Err(Error::runtime(
            format!(
                "cannot apply operator `{}` to `{}` and `{}`",
                op.symbol(),
                x.type_name(),
                y.type_name()
            ),
            span,
        )),
    }
}

fn compare(op: BinaryOp, a: &Value, b: &Value, span: Span) -> Result<Value, Error> {
    match op {
        BinaryOp::Eq => return Ok(Value::Bool(a == b)),
        BinaryOp::Ne => return Ok(Value::Bool(a != b)),
        _ => {}
    }

    let ordering = match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.partial_cmp(y),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        _ => {
            return Err(Error::runtime(
                format!(
                    "cannot compare `{}` with `{}`",
                    a.type_name(),
                    b.type_name()
                ),
                span,
            ));
        }
    };

    let result = match ordering {
        None => false,
        Some(ordering) => match op {
            BinaryOp::Lt => ordering.is_lt(),
            BinaryOp::Le => ordering.is_le(),
            BinaryOp::Gt => ordering.is_gt(),
            _ => ordering.is_ge(),
        },
    };

    Ok(Value::Bool(result))
}

fn expect_bool(val: &Value, span: Span) -> Result<bool, Error> {
    match val {
        Value::Bool(x) => Ok(*x),
        other => Err(Error::runtime(
            format!(
                "mismatched type: expected `bool`, found `{}`",
                other.type_name()
            ),
            span,
        )),
    }
}
