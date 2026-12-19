use std::{
    fmt::Display,
    ops::{Add, Div, Mul, Neg, Not, Sub},
    rc::Rc,
};

use crate::{Chunk, vm::RuntimeError};

#[derive(Debug, Clone)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Nil,
    Function(Function),
    NativeFunction(NativeFunction),
    Closure(Closure),
    Obj(Obj),
}

impl Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => {
                if n.trunc() != *n {
                    write!(f, "{n}")
                } else {
                    write!(f, "{n}.0")
                }
            }
            Self::Bool(b) => write!(f, "{b}"),
            Self::Nil => write!(f, "nil"),
            Self::Function(fun) => write!(f, "{}", fun),
            Self::NativeFunction(nfun) => write!(f, "{}", nfun),
            Self::Closure(closure) => write!(f, "{}", closure.func),
            Self::Obj(obj) => match obj {
                Obj::String(s) => write!(f, "\"{s}\""),
                Obj::Upvalue(_) => unreachable!("Not expected to be displayed."),
            },
        }
    }
}

impl Neg for Value {
    type Output = Result<Self, RuntimeError>;
    fn neg(self) -> Self::Output {
        match self {
            Self::Number(n) => Ok(Self::Number(-n)),
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
}

impl Add for Value {
    type Output = Result<Self, RuntimeError>;
    fn add(self, rhs: Self) -> Self::Output {
        match (self, rhs) {
            (Self::Number(a), Self::Number(b)) => Ok(Self::Number(a + b)),
            (Self::Obj(Obj::String(a)), Self::Obj(Obj::String(b))) => {
                Ok(Self::Obj(Obj::String(format!("{a}{b}"))))
            }
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
}

impl Sub for Value {
    type Output = Result<Self, RuntimeError>;
    fn sub(self, rhs: Self) -> Self::Output {
        match (self, rhs) {
            (Self::Number(l), Self::Number(r)) => Ok(Self::Number(l - r)),
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
}

impl Mul for Value {
    type Output = Result<Self, RuntimeError>;
    fn mul(self, rhs: Self) -> Self::Output {
        match (self, rhs) {
            (Self::Number(l), Self::Number(r)) => Ok(Self::Number(l * r)),
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
}

impl Div for Value {
    type Output = Result<Self, RuntimeError>;
    fn div(self, rhs: Self) -> Self::Output {
        match (self, rhs) {
            (Self::Number(l), Self::Number(r)) => Ok(Self::Number(l / r)),
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Nil, Self::Nil) => true,
            _ => false,
        }
    }
}

impl PartialOrd for Value {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => Some(a.total_cmp(b)),
            (Self::Bool(a), Self::Bool(b)) => a.partial_cmp(b),
            _ => None,
        }
    }
}

impl Not for Value {
    type Output = Value;

    fn not(self) -> Self::Output {
        match self {
            Self::Number(n) => Self::Bool(!(n == 0.0)),
            Self::Bool(v) => Self::Bool(!v),
            Self::Nil => Self::Bool(true),
            _ => todo!(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Obj {
    String(String),
    Upvalue(ObjUpvalue),
}

#[derive(Debug, Clone)]
pub struct Function {
    pub(crate) name: String,
    // Number of arguments
    #[allow(dead_code)]
    pub(crate) arity: usize,
    pub(crate) chunk: Chunk,
}

impl Function {
    pub fn new(name: String, arity: usize) -> Self {
        Self {
            name,
            arity,
            chunk: Chunk::new(),
        }
    }
}

impl Default for Function {
    fn default() -> Self {
        Self {
            name: "".to_owned(),
            arity: 0,
            chunk: Chunk::default(),
        }
    }
}

impl std::fmt::Display for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<fun {}>", self.name)
    }
}

pub type NativeFn = fn(&[Value]) -> Result<Value, String>;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct NativeFunction {
    pub(crate) name: String,
    pub(crate) arity: usize,
    pub(crate) function: NativeFn,
}

impl std::fmt::Display for NativeFunction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<native fn {}>", self.name)
    }
}

#[derive(Debug, Clone)]
pub struct Closure {
    pub(crate) func: Rc<Function>,
    pub(crate) upvalues: Vec<Rc<ObjUpvalue>>,
}

#[derive(Debug, Clone)]
pub struct ObjUpvalue {
    pub(crate) loc: *mut Value,
}

impl ObjUpvalue {
    pub fn new(loc: *mut Value) -> Self {
        Self { loc }
    }
}
