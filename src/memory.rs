use crate::value::Obj;

pub(crate) struct Heap {
    objs: Vec<Option<Obj>>,
    /// Stores IDs of cleared objects in self.objs. If empty, then new object will be simply pushed
    /// at the end of self.ojbs.
    free_ids: Vec<usize>,
}

impl Heap {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            objs: Vec::with_capacity(capacity),
            free_ids: Vec::new(),
        }
    }

    /// Allocates an object on the heap. Reuses emptied slots whenever possible.
    pub(crate) fn allocate(&mut self, obj: Obj) -> ObjId {
        if self.free_ids.is_empty() {
            self.objs.push(Some(obj));
            ObjId(self.objs.len() - 1)
        } else {
            let id = self
                .free_ids
                .pop()
                .expect("At least one ID in the Vec is known at this point.");
            self.objs[id] = Some(obj);
            ObjId(id)
        }
    }

    pub(crate) fn get(&self, id: &ObjId) -> Option<&Obj> {
        self.objs.get(id.0).and_then(|v| v.as_ref())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ObjId(usize);

impl std::fmt::Display for ObjId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
