use std::{
    fmt::Display,
    ops::{Deref, Div, Mul, Neg, Not, Sub},
};

use crate::{
    Chunk,
    memory::{Heap, Id},
    vm::RuntimeError,
};

#[derive(Debug, Clone)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Nil,
    String(Id<String>),
    // TODO: function are not really exposed as values though, as they should be immediately
    // converted to closures, so keeping them as a Value variant seems kinda wrong. Come back to it
    // later.
    Function(Id<Function>),
    Closure(Id<Closure>),
    NativeFunction(Id<NativeFunction>),
    Upvalue(Id<UpvalueLoc>),
}

impl Value {
    pub(crate) fn display(&self, heap: &Heap) -> String {
        match self {
            Self::Number(n) => {
                if n.trunc() != *n {
                    format!("{n}")
                } else {
                    format!("{n}.0")
                }
            }
            Self::Bool(b) => format!("{b}"),
            Self::Nil => "nil".to_owned(),
            // Self::Obj(id) => write!(f, "<obj {}>", id),
            // Self::Obj(obj_id) => {
            //     let obj = heap.get(obj_id).expect("Should be a value.");
            //     match obj {
            //         Obj::NativeFunction(nfun) => format!("{}", nfun),
            //         Obj::Upvalue(_) => unreachable!("Not expected to be displayed."),
            //     }
            // }
            Self::String(id) => {
                let s = heap.strings.get(id).expect("Should be a value.");
                format!("\"{s}\"")
            }
            Self::Function(id) => {
                let func = heap.functions.get(id).expect("Should be a value.");
                format!("{}", func)
            }
            Self::Closure(id) => {
                let closure = heap.closures.get(id).expect("Should be a value.");
                format!("{}", closure.func)
            }
            Self::NativeFunction(id) => {
                let nfun = heap.native_functions.get(id).expect("Should be a value.");
                format!("{}", nfun)
            }
            Self::Upvalue(id) => {
                let upv = heap.upvalues.get(id).expect("Should be a value.");
                upv.display(heap).to_string()
            }
        }
    }

    pub(crate) fn add(self, rhs: Self, heap: &mut Heap) -> Result<Self, RuntimeError> {
        // TODO: handle upvalues
        match (self, rhs) {
            (Self::Number(a), Self::Number(b)) => Ok(Self::Number(a + b)),
            // TODO: handle a case when the right side is upvalue to a string
            (Self::String(string_id_a), Self::String(string_id_b)) => {
                let a = heap
                    .strings
                    .get(&string_id_a)
                    .expect("Should be a valid string.");
                let b = heap
                    .strings
                    .get(&string_id_b)
                    .expect("Should be a valid string.");
                let res_string_id = heap.strings.allocate(format!("{a}{b}"));
                Ok(Self::String(res_string_id))
            }
            _ => Err(RuntimeError::UnsupportedOperands),
        }
    }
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
            Self::String(id) => write!(f, "String[{}]", id),
            Self::Function(id) => write!(f, "Function[{}]", id),
            Self::Closure(id) => write!(f, "Closure[{}]", id),
            Self::NativeFunction(id) => write!(f, "NativeFunction[{}]", id),
            Self::Upvalue(id) => write!(f, "Upvalue[{}]", id),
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
    String(Id<String>),
    Upvalue(ObjUpvalue),
    Function(Id<Function>),
    NativeFunction(NativeFunction),
    Closure(Closure),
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

// TODO: come up with the better name so that it's not that easy to mix it with the NativeFunction struct name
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
    pub(crate) func: Id<Function>,
    pub(crate) upvalues: Vec<Id<UpvalueLoc>>,
}

#[derive(Debug, Clone)]
pub struct ObjUpvalue {
    pub(crate) loc: UpvalueLoc,
}

impl ObjUpvalue {
    pub fn new(loc: *mut Value) -> Self {
        Self {
            loc: UpvalueLoc::Stack(loc),
        }
    }
}

#[derive(Debug, Clone)]
pub enum UpvalueLoc {
    Stack(*mut Value),
    Heap(Box<Value>),
}

impl UpvalueLoc {
    pub(crate) fn set(&mut self, value: Value) {
        match self {
            Self::Stack(ptr) => unsafe {
                **ptr = value;
            },
            Self::Heap(v) => {
                **v = value;
            }
        }
    }

    pub(crate) fn as_value(&self) -> &Value {
        match self {
            Self::Stack(ptr) => unsafe { ptr.as_ref_unchecked() },
            Self::Heap(v) => v.as_ref(),
        }
    }

    pub fn hoist_to_heap(&mut self) {
        match self {
            Self::Heap(_) => panic!("Upvalue on the heap already."),
            Self::Stack(ptr) => unsafe {
                *self = Self::Heap(Box::new((**ptr).to_owned()));
            },
        }
    }
}

impl Deref for UpvalueLoc {
    type Target = Value;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Stack(ptr) => unsafe { ptr.as_ref_unchecked() },
            Self::Heap(v) => v.as_ref(),
        }
    }
}

impl PartialEq for UpvalueLoc {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stack(s1), Self::Stack(s2)) => s1 == s2,
            (Self::Heap(h1), Self::Heap(h2)) => h1 == h2,
            _ => false,
        }
    }
}

impl PartialEq<*mut Value> for UpvalueLoc {
    fn eq(&self, other: &*mut Value) -> bool {
        match self {
            Self::Stack(v) => v == other,
            _ => false,
        }
    }
}

impl PartialOrd<*mut Value> for UpvalueLoc {
    fn partial_cmp(&self, other: &*mut Value) -> Option<std::cmp::Ordering> {
        match self {
            Self::Stack(v) => Some(v.cmp(other)),
            _ => None,
        }
    }
}
