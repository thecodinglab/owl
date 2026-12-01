use std::{
    cell::{Cell, Ref, RefCell},
    fmt,
    rc::Rc,
};

#[derive(Debug, Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Number(f64),
    Str(String),
    Ref(Reference),
    // TODO array, func
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::Ref(r) if r.mutable => "mutable reference",
            Value::Ref(_) => "reference",
        }
    }
}

impl Value {
    pub fn is_copy(&self) -> bool {
        match self {
            Value::Nil | Value::Bool(_) | Value::Number(_) => true,
            Value::Ref(r) => !r.mutable,
            Value::Str(_) => false,
        }
    }

    fn write(&self, out: &mut String, quoted: bool) {
        match self {
            Value::Nil => out.push_str("nil"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&format_number(*n)),
            Value::Str(s) if quoted => out.push_str(&format!("{s:?}")),
            Value::Str(s) => out.push_str(s),
            Value::Ref(r) if quoted => {
                if r.mutable {
                    out.push_str("&mut ")
                } else {
                    out.push_str("&")
                }
                r.get().write(out, quoted);
            }
            Value::Ref(r) => r.get().write(out, quoted),
        };
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Nil, Self::Nil) => true,
            (Self::Bool(x), Self::Bool(y)) => x == y,
            (Self::Number(x), Self::Number(y)) => x == y,
            (Self::Str(x), Self::Str(y)) => x == y,
            (Self::Ref(x), Self::Ref(y)) => *x.get() == *y.get(),
            _ => false,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        self.write(&mut out, false);
        f.write_str(&out)
    }
}

pub(crate) struct Slot {
    pub(crate) name: String,
    pub(crate) mutable: bool,
    pub(crate) value: RefCell<Option<Value>>,

    shared: Cell<usize>,
    exclusive: Cell<bool>,
    loans: Cell<usize>,
}

impl Slot {
    pub(crate) fn new(name: &str, mutable: bool, value: Value) -> Rc<Slot> {
        Rc::new(Slot {
            name: name.into(),
            mutable,
            value: RefCell::new(Some(value)),
            shared: Cell::new(0),
            exclusive: Cell::new(false),
            loans: Cell::new(0),
        })
    }

    pub(crate) fn is_shared(&self) -> bool {
        self.shared.get() > 0
    }

    pub(crate) fn is_exclusive(&self) -> bool {
        self.exclusive.get()
    }

    pub(crate) fn is_borrowed(&self) -> bool {
        self.is_shared() || self.is_exclusive()
    }

    pub(crate) fn is_loaned(&self) -> bool {
        self.loans.get() > 0
    }
}

pub(crate) struct Loan {
    lock: Option<Rc<Slot>>,
    mutable: bool,
    direct: bool,
    _parent: Option<Rc<Loan>>,
}

impl Loan {
    pub(crate) fn direct(slot: &Rc<Slot>, mutable: bool) -> Rc<Loan> {
        Loan::new(Some(slot.clone()), mutable, true, None)
    }

    pub(crate) fn reborrow(parent: Rc<Loan>, root: Option<&Rc<Slot>>, mutable: bool) -> Rc<Loan> {
        Loan::new(root.cloned(), mutable, false, Some(parent))
    }

    fn new(
        lock: Option<Rc<Slot>>,
        mutable: bool,
        direct: bool,
        parent: Option<Rc<Loan>>,
    ) -> Rc<Loan> {
        if let Some(slot) = &lock {
            if mutable {
                slot.exclusive.set(true);
            } else {
                slot.shared.set(slot.shared.get() + 1);
            }
            if direct {
                slot.loans.set(slot.loans.get() + 1);
            }
        }
        Rc::new(Loan {
            lock,
            mutable,
            direct,
            _parent: parent,
        })
    }
}

impl Drop for Loan {
    fn drop(&mut self) {
        let Some(slot) = &self.lock else { return };
        if self.mutable {
            slot.exclusive.set(false);
        } else {
            slot.shared.set(slot.shared.get() - 1);
        }
        if self.direct {
            slot.loans.set(slot.loans.get() - 1);
        }
    }
}

#[derive(Clone)]
pub struct Reference {
    pub(crate) target: Rc<Slot>,
    pub(crate) mutable: bool,
    pub(crate) loan: Rc<Loan>,
}

impl Reference {
    pub fn get(&self) -> Ref<'_, Value> {
        Ref::map(self.target.value.borrow(), |value| {
            value.as_ref().expect("a borrowed value is never moved")
        })
    }
}

impl fmt::Debug for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reference")
            .field("target", &self.target.name)
            .field("mutable", &self.mutable)
            .finish()
    }
}

pub fn format_number(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e16 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}
