use std::{
    cell::Ref,
    collections::HashMap,
    io::{self, Write},
    ops::Deref,
    rc::{Rc, Weak},
};

use crate::{
    ast::{BinaryOp, Block, Expr, ExprKind, LogicalOp, Param, Program, Stmt, UnaryOp},
    error::{Error, Span},
    value::{Loan, Reference, Slot, Value},
};

const MAX_CALL_DEPTH: usize = 200;

// storage

struct Function {
    name: String,
    params: Vec<Param>,
    body: Block,
    scope: Weak<Scope>,
}

#[derive(Debug, Clone, Copy)]
enum Builtin {
    Print,
    Debug,
    Type,
}

impl Builtin {
    fn lookup(name: &str) -> Option<Builtin> {
        match name {
            "print" => Some(Builtin::Print),
            "debug" => Some(Builtin::Debug),
            "type" => Some(Builtin::Type),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Builtin::Print => "print",
            Builtin::Debug => "debug",
            Builtin::Type => "type",
        }
    }

    fn arity(self) -> Option<usize> {
        match self {
            Builtin::Print => None,
            Builtin::Debug => Some(1),
            Builtin::Type => Some(1),
        }
    }
}

enum Callee {
    Function(Rc<Function>),
    Builtin(Builtin),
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

struct Place {
    slot: Rc<Slot>,
    name: String,
    via: Option<Via>,
}

struct Via {
    reference: Reference,
    root: Option<Rc<Slot>>,
    writable: bool,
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
    Borrowed(Reference),
}

enum OperandRef<'a> {
    Temporary(&'a Value),
    Borrowed(Ref<'a, Value>),
}

impl Operand {
    fn get(&self) -> OperandRef<'_> {
        match self {
            Operand::Temporary(value) => OperandRef::Temporary(value),
            Operand::Borrowed(reference) => OperandRef::Borrowed(reference.get()),
        }
    }
}

impl Deref for OperandRef<'_> {
    type Target = Value;

    fn deref(&self) -> &Value {
        match self {
            OperandRef::Temporary(value) => value,
            OperandRef::Borrowed(value) => value,
        }
    }
}

// interpreter

pub struct Interpreter {
    frames: Vec<Frame>,
    stdout: Box<dyn Write>,
    stderr: Box<dyn Write>,
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

impl Interpreter {
    pub fn new() -> Self {
        Self::with_output(io::stdout(), io::stderr())
    }

    /// Creates an interpreter whose `print` writes to `stdout` and whose
    /// `debug` writes to `stderr`.
    pub fn with_output(stdout: impl Write + 'static, stderr: impl Write + 'static) -> Self {
        Interpreter {
            frames: vec![Frame {
                slots: Vec::new(),
                scope: Scope::root(),
            }],
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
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
        let locals = frame.slots.split_off(mark);
        frame.scope = outer;
        drop_locals(result, locals, block.span)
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

            ExprKind::Var(_) | ExprKind::Deref(_) => self.eval_place(expr),
            ExprKind::Borrow {
                mutable,
                expr: inner,
            } => self.eval_borrow(*mutable, inner),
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
                Ok(compare(op, &a.get(), &b.get(), span)?)
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Rem => {
                let a = self.eval(lhs)?;
                let b = self.eval_operand(rhs)?;
                Ok(arithmetic(op, &a, &b.get(), span)?)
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
        let place = self.resolve_place(target)?;
        check_write(&place, span)?;
        let new = match op {
            None => value,
            Some(op) => {
                let current = place.slot.value.borrow();
                let current = current
                    .as_ref()
                    .ok_or_else(|| moved(&place.name, target.span))?;
                arithmetic(op, current, &value, span)?
            }
        };
        let old = place.slot.value.borrow_mut().replace(new);
        drop(old);
        Ok(Value::Nil)
    }

    // calls

    fn eval_call(&mut self, callee: &Expr, args: &[Expr], span: Span) -> Eval<Value> {
        let function = match self.resolve_function(callee)? {
            Callee::Function(function) => function,
            Callee::Builtin(builtin) => return self.call_builtin(builtin, args, span),
        };
        check_arity(&function.name, function.params.len(), args.len(), span)?;
        let args = self.eval_args(args)?;
        self.call_function(&function, args, span)
    }

    fn eval_args(&mut self, args: &[Expr]) -> Eval<Vec<Value>> {
        args.iter().map(|expr| self.eval(expr)).collect()
    }

    fn resolve_function(&self, callee: &Expr) -> Result<Callee, Error> {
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
        if let Some(function) = self.frame().scope.lookup(name) {
            return Ok(Callee::Function(function));
        }
        Builtin::lookup(name).map(Callee::Builtin).ok_or_else(|| {
            Error::runtime(
                format!("cannot find function `{name}` in this scope"),
                callee.span,
            )
        })
    }

    fn call_builtin(&mut self, builtin: Builtin, args: &[Expr], span: Span) -> Eval<Value> {
        if let Some(arity) = builtin.arity() {
            check_arity(builtin.name(), arity, args.len(), span)?;
        }
        match builtin {
            Builtin::Print => {
                let operands = args
                    .iter()
                    .map(|arg| self.eval_operand(arg))
                    .collect::<Eval<Vec<_>>>()?;
                let line = operands
                    .iter()
                    .map(|operand| operand.get().to_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(self.stdout, "{line}");
                Ok(Value::Nil)
            }
            Builtin::Debug => {
                let value = self.eval(&args[0])?;
                let _ = writeln!(self.stderr, "{value:?}");
                Ok(value)
            }
            Builtin::Type => {
                let value = self.eval(&args[0])?;
                Ok(Value::Str(value.type_name().into()))
            }
        }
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
        let frame = self.frames.pop().expect("the call pushed a frame");
        let result = drop_locals(result, frame.slots, function.body.span);

        match result {
            Ok(value) | Err(Flow::Return(value)) => Ok(value),
            Err(flow) => Err(escaped(flow, "a function body", function.body.span).into()),
        }
    }

    // variables

    fn eval_place(&mut self, expr: &Expr) -> Eval<Value> {
        let place = self.resolve_place(expr)?;
        check_use(&place, expr.span)?;
        let mut cell = place.slot.value.borrow_mut();
        let value = match cell.as_ref() {
            None => return Err(moved(&place.name, expr.span).into()),
            Some(value) if value.is_copy() => value.clone(),
            Some(_) => {
                check_move(&place, expr.span)?;
                cell.take().expect("checked above")
            }
        };
        Ok(value)
    }

    fn eval_operand(&mut self, expr: &Expr) -> Eval<Operand> {
        if expr.kind.is_place() {
            let place = self.resolve_place(expr)?;
            Ok(Operand::Borrowed(borrow(place, false, expr.span)?))
        } else {
            Ok(Operand::Temporary(self.eval(expr)?))
        }
    }

    fn eval_borrow(&mut self, mutable: bool, expr: &Expr) -> Eval<Value> {
        if !expr.kind.is_place() {
            let value = self.eval(expr)?;
            let slot = Slot::new("temporary", true, value);
            let loan = Loan::direct(&slot, mutable);
            return Ok(Value::Ref(Reference {
                target: slot,
                mutable,
                loan,
            }));
        }
        let place = self.resolve_place(expr)?;
        Ok(Value::Ref(borrow(place, mutable, expr.span)?))
    }

    fn resolve_place(&mut self, expr: &Expr) -> Eval<Place> {
        match &expr.kind {
            ExprKind::Var(_) => {
                let slot = self.resolve_slot(expr)?;
                Ok(Place {
                    name: slot.name.clone(),
                    slot,
                    via: None,
                })
            }
            ExprKind::Deref(inner) => self.resolve_deref(inner, expr.span),
            _ => Err(Error::runtime("expected a place expression", expr.span).into()),
        }
    }

    fn resolve_deref(&mut self, inner: &Expr, span: Span) -> Eval<Place> {
        let (reference, name, root, writable) = if inner.kind.is_place() {
            let place = self.resolve_place(inner)?;
            check_use(&place, inner.span)?;
            let reference = match place.slot.value.borrow().as_ref() {
                Some(Value::Ref(reference)) => reference.clone(),
                Some(other) => return Err(cannot_deref(other, span).into()),
                None => return Err(moved(&place.name, inner.span).into()),
            };
            let (root, writable) = match place.via {
                None => (Some(place.slot), true),
                Some(via) => (via.root, via.writable),
            };
            (reference, place.name, root, writable)
        } else {
            match self.eval(inner)? {
                Value::Ref(reference) => (reference, "<temporary>".to_string(), None, true),
                other => return Err(cannot_deref(&other, span).into()),
            }
        };
        Ok(Place {
            slot: reference.target.clone(),
            name: format!("*{name}"),
            via: Some(Via {
                writable: writable && reference.mutable,
                reference,
                root,
            }),
        })
    }

    fn resolve_slot(&self, expr: &Expr) -> Result<Rc<Slot>, Error> {
        let ExprKind::Var(name) = &expr.kind else {
            return Err(Error::runtime("expected a variable", expr.span));
        };
        self.lookup_local(name).ok_or_else(|| {
            let is_function =
                self.frame().scope.lookup(name).is_some() || Builtin::lookup(name).is_some();
            let message = if is_function {
                format!("`{name}` is a function and cannot be used as a value")
            } else {
                format!("cannot find value `{name}` in this scope")
            };
            Error::runtime(message, expr.span)
        })
    }
}

fn check_arity(name: &str, expected: usize, supplied: usize, span: Span) -> Result<(), Error> {
    if expected == supplied {
        return Ok(());
    }
    Err(Error::runtime(
        format!(
            "function `{name}` takes {} but {} {} supplied",
            plural(expected, "argument"),
            plural(supplied, "argument"),
            if supplied == 1 { "was" } else { "were" },
        ),
        span,
    ))
}

fn moved(name: &str, span: Span) -> Error {
    Error::runtime(format!("use of moved value: `{name}`"), span)
}

fn cannot_deref(value: &Value, span: Span) -> Error {
    Error::runtime(
        format!("type `{}` cannot be dereferenced", value.type_name()),
        span,
    )
}

// borrow checking

fn check_use(place: &Place, span: Span) -> Result<(), Error> {
    let locked = match &place.via {
        None => place.slot.is_exclusive(),
        Some(via) => via.root.as_ref().is_some_and(|root| root.is_exclusive()),
    };
    if locked {
        return Err(Error::runtime(
            format!(
                "cannot use `{}` because it was mutably borrowed",
                place.name
            ),
            span,
        ));
    }
    Ok(())
}

fn check_move(place: &Place, span: Span) -> Result<(), Error> {
    let message = match &place.via {
        None if place.slot.is_borrowed() => {
            format!("cannot move out of `{}` because it is borrowed", place.name)
        }
        None => return Ok(()),
        Some(via) => format!(
            "cannot move out of `{}` which is behind a {} reference",
            place.name,
            if via.reference.mutable {
                "mutable"
            } else {
                "shared"
            }
        ),
    };
    Err(Error::runtime(message, span))
}

fn check_write(place: &Place, span: Span) -> Result<(), Error> {
    let name = &place.name;
    let message = match &place.via {
        None if !place.slot.mutable => {
            format!("cannot assign twice to immutable variable `{name}`")
        }
        None if place.slot.is_borrowed() => {
            format!("cannot assign to `{name}` because it is borrowed")
        }
        None => return Ok(()),
        Some(via) if !via.writable => {
            format!("cannot assign to `{name}`, which is behind a `&` reference")
        }
        Some(via) if via.root.as_ref().is_some_and(|root| root.is_borrowed()) => {
            format!("cannot assign to `{name}` because it is borrowed")
        }
        Some(_) => return Ok(()),
    };
    Err(Error::runtime(message, span))
}

fn borrow(place: Place, mutable: bool, span: Span) -> Result<Reference, Error> {
    let name = &place.name;
    match place.via {
        None => {
            let slot = place.slot;
            if slot.value.borrow().is_none() {
                return Err(Error::runtime(
                    format!("borrow of moved value: `{name}`"),
                    span,
                ));
            }
            if mutable && !slot.mutable {
                return Err(Error::runtime(
                    format!("cannot borrow `{name}` as mutable, as it is not declared as mutable"),
                    span,
                ));
            }
            check_conflict(&slot, mutable, name, span)?;
            let loan = Loan::direct(&slot, mutable);
            Ok(Reference {
                target: slot,
                mutable,
                loan,
            })
        }
        Some(via) => {
            if mutable && !via.writable {
                return Err(Error::runtime(
                    format!("cannot borrow `{name}` as mutable, as it is behind a `&` reference"),
                    span,
                ));
            }
            if let Some(root) = &via.root {
                check_conflict(root, mutable, name, span)?;
            }
            if !via.reference.mutable {
                return Ok(via.reference);
            }
            let loan = Loan::reborrow(via.reference.loan, via.root.as_ref(), mutable);
            Ok(Reference {
                target: place.slot,
                mutable,
                loan,
            })
        }
    }
}

fn check_conflict(slot: &Slot, mutable: bool, name: &str, span: Span) -> Result<(), Error> {
    let message = if slot.is_exclusive() && mutable {
        format!("cannot borrow `{name}` as mutable more than once at a time")
    } else if slot.is_exclusive() {
        format!("cannot borrow `{name}` as immutable because it is also borrowed as mutable")
    } else if slot.is_shared() && mutable {
        format!("cannot borrow `{name}` as mutable because it is also borrowed as immutable")
    } else {
        return Ok(());
    };
    Err(Error::runtime(message, span))
}

fn drop_locals<T>(result: Eval<T>, locals: Vec<Rc<Slot>>, span: Span) -> Eval<T> {
    for slot in locals.iter().rev() {
        let value = slot.value.borrow_mut().take();
        drop(value);
    }
    if matches!(result, Err(Flow::Error(_))) {
        return result;
    }
    if let Some(slot) = locals.iter().find(|slot| slot.is_loaned()) {
        return Err(
            Error::runtime(format!("`{}` does not live long enough", slot.name), span).into(),
        );
    }
    result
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
        (op, Value::Ref(reference)) => unary(op, &reference.get(), span),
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
    if let Value::Ref(reference) = b {
        return arithmetic(op, a, &reference.get(), span);
    }
    if let Value::Ref(reference) = a {
        let target = reference.get();
        if let Value::Number(_) = *target {
            return arithmetic(op, &target, b, span);
        }
    }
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
        (Value::Ref(x), Value::Ref(y)) => return compare(op, &x.get(), &y.get(), span),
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
