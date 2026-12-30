use std::{collections::HashSet, marker::PhantomData};

use crate::value::{Closure, Function, NativeFunction, UpvalueLoc};

const DEBUG_STRESS_GC: bool = true;

pub struct Heap {
    pub(crate) strings: Arena<String>,
    pub(crate) functions: Arena<Function>,
    pub(crate) closures: Arena<Closure>,
    pub(crate) native_functions: Arena<NativeFunction>,
    pub(crate) upvalues: Arena<UpvalueLoc>,
}

impl Heap {
    pub(crate) fn new() -> Self {
        Self {
            strings: Arena::new(),
            functions: Arena::new(),
            closures: Arena::new(),
            native_functions: Arena::new(),
            upvalues: Arena::new(),
        }
    }
}

pub struct Arena<T> {
    values: Vec<Option<T>>,
    /// Stores IDs of cleared objects in self.objs. If empty, then new object will be simply pushed
    /// at the end of self.objs.
    free_idxs: HashSet<usize>,
    marked_idxs: HashSet<usize>,
}

impl<T> Arena<T> {
    fn new() -> Self {
        Self {
            values: Vec::new(),
            free_idxs: HashSet::new(),
            marked_idxs: HashSet::new(),
        }
    }

    pub(crate) fn allocate(&mut self, val: T) -> Id<T> {
        if let Some(id) = self.free_idxs.iter().next().cloned() {
            self.values[id] = Some(val);
            self.free_idxs.remove(&id);
            Id::new(id)
        } else {
            self.values.push(Some(val));
            Id::new(self.values.len() - 1)
        }
    }

    pub(crate) fn get(&self, id: &Id<T>) -> Option<&T> {
        self.values.get(id.idx).and_then(|v| v.as_ref())
    }

    pub(crate) fn get_mut(&mut self, id: &Id<T>) -> Option<&mut T> {
        self.values.get_mut(id.idx).and_then(|v| v.as_mut())
    }

    pub(crate) fn set(&mut self, id: &Id<T>, val: T) {
        self.values[id.idx] = Some(val);
    }

    pub(crate) fn mark(&mut self, id: &Id<T>) {
        self.marked_idxs.insert(id.idx);
    }

    pub(crate) fn remove(&mut self, id: &Id<T>) {
        self.values[id.idx] = None;
    }

    pub(crate) fn collect_garbage(&mut self) {
        for idx in self.marked_idxs.drain() {
            self.values[idx] = None;
            self.free_idxs.insert(idx);
        }
    }
}

#[derive(Debug)]
pub struct Id<T> {
    idx: usize,
    _phantom: PhantomData<T>,
}

impl<T> Id<T> {
    fn new(idx: usize) -> Self {
        Self {
            idx,
            _phantom: PhantomData,
        }
    }
}

// Implement Copy and Clone manually because of the naive Copy implementation when PhantomData<T> is
// involved that makes the Id type to lose its Copy because underlying T does could not implement it.
impl<T> Copy for Id<T> {}
impl<T> Clone for Id<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> std::fmt::Display for Id<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}[{}]", std::any::type_name::<Self>(), self.idx)
    }
}
