use std::collections::HashSet;

use crate::value::{Function, Obj, Value};

const DEBUG_STRESS_GC: bool = true;

pub struct Heap {
    objs: Vec<Option<Obj>>,
    /// Stores IDs of cleared objects in self.objs. If empty, then new object will be simply pushed
    /// at the end of self.ojbs.
    free_ids: HashSet<usize>,
    marked_objs: HashSet<usize>,
}

impl Heap {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            objs: Vec::with_capacity(capacity),
            free_ids: HashSet::new(),
            marked_objs: HashSet::new(),
        }
    }

    /// Allocates an object on the heap. Reuses emptied slots whenever possible.
    pub(crate) fn allocate(&mut self, obj: Obj) -> ObjId {
        println!("=> Allocating {obj:?}");
        if let Some(id) = self.free_ids.iter().next().cloned() {
            self.objs[id] = Some(obj);
            self.free_ids.remove(&id);
            ObjId(id)
        } else {
            self.objs.push(Some(obj));
            ObjId(self.objs.len() - 1)
        }
    }

    pub(crate) fn get(&self, id: &ObjId) -> Option<&Obj> {
        self.objs.get(id.0).and_then(|v| v.as_ref())
    }

    pub(crate) fn function_by_value(&self, val: &Value) -> Option<&Function> {
        let Value::Obj(id) = val else {
            return None;
        };
        match self.objs.get(id.0)? {
            Some(Obj::Function(func)) => Some(func),
            _ => None,
        }
    }

    pub(crate) fn set(&mut self, id: &ObjId, obj: Obj) {
        self.objs[id.0] = Some(obj);
    }

    pub(crate) fn mark(&mut self, id: &ObjId) {
        self.marked_objs.insert(id.0);
        println!("=> Marked {id:?}");
    }

    #[inline]
    fn remove(&mut self, id: &ObjId) {
        self.objs[id.0] = None;
    }

    pub(crate) fn collect_garbage(&mut self) {
        println!("=> GC start");
        for idx in self.marked_objs.drain() {
            println!("=> Collecting object[{idx}]");
            self.objs[idx] = None;
            self.free_ids.insert(idx);
        }
        println!("=> GC end");
    }
}

#[derive(Debug, Clone)]
pub struct ObjId(usize);

impl std::fmt::Display for ObjId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
