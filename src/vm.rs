use std::{
    collections::HashMap,
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    Chunk, OpCode,
    compiler::{CompileError, compile},
    memory::{Heap, Id},
    value::{Closure, Function, NativeFunction, Upvalue, Value},
};

pub struct Vm<W: Write = io::Stdout, E: Write = io::Stderr> {
    // chunk: Option<Chunk>,
    // src: &'src str,
    // cursor: *const u8,
    tracing: bool,
    // TODO: make into a box over fixed slice so that we know it's not reallocated on resize when
    // close to capacity limit. On the other hand, Vec::with_capacity says that it will hold at
    // least `capacity` number of elements without reallocating. So it's the same thing, but we
    // waste some memory because it probably allocates a bit more than specified. So it's more of a
    // memory optimization problem than something that will break runtime.
    stack: Vec<Value>,
    heap: Heap,
    // TODO: limit max frames
    frames: Vec<CallFrame>,
    writer: W,
    error_writer: E,
    globals: HashMap<String, Value>,
    open_upvalues: Vec<Id<Upvalue>>,
}

impl Vm<io::Stdout> {
    pub fn new() -> Self {
        Self::with_writers(io::stdout(), io::stderr())
    }
}

impl<W: Write, E: Write> Vm<W, E> {
    const STACK_MAX: usize = 256;

    pub fn with_writers(writer: W, error_writer: E) -> Self {
        let mut heap = Heap::new();
        let globals = {
            let clock_obj_id = heap.native_functions.allocate(NativeFunction {
                name: "clock".to_owned(),
                arity: 0,
                function: clock,
            });
            HashMap::from_iter([("clock".to_owned(), Value::NativeFunction(clock_obj_id))])
        };

        Self {
            tracing: false,
            stack: Vec::with_capacity(Self::STACK_MAX),
            heap,
            frames: Vec::new(),
            writer,
            error_writer,
            globals,
            open_upvalues: Vec::new(),
        }
    }

    pub fn enable_tracing(&mut self) {
        self.tracing = true;
    }

    pub fn interpret(&mut self, src: &str) -> Result<(), VmError> {
        let func = match compile(src, &mut self.heap) {
            Ok(v) => v,
            Err(errors) => {
                for error in &errors {
                    writeln!(self.error_writer, "{}", error)?;
                }
                return Err(VmError::CompileErrors(errors));
            }
        };
        func.chunk.disassemble("chunk", &mut self.heap);
        let func_id = self.heap.functions.allocate(func);
        self.stack.push(Value::Nil);
        let closure_id = self.heap.closures.allocate(Closure {
            func: func_id,
            upvalues: Vec::new(),
        });
        self.frames.push(CallFrame::new(closure_id, func_id, 0));
        self.interpret_cur_frame()?;
        Ok(())
    }

    fn frame_idx(&self) -> usize {
        self.frames.len() - 1
    }

    fn frame(&self) -> &CallFrame {
        &self.frames[self.frames.len() - 1]
    }

    /// Current frame.
    fn frame_mut(&mut self) -> &mut CallFrame {
        let idx = self.frames.len() - 1;
        &mut self.frames[idx]
    }

    fn frame_func(&self) -> &Function {
        self.heap
            .functions
            .get(&self.frames[self.frames.len() - 1].func)
            .expect("Frame function must be on the heap.")
    }

    /// Current chunk.
    fn chunk(&self) -> &Chunk {
        &self.frame_func().chunk
    }

    fn interpret_cur_frame(&mut self) -> Result<(), VmError> {
        if self.chunk().code.is_empty() {
            todo!("Return error that the chunk bytecode vec is empty");
        }

        let mut last_frame: isize = -1;
        while self
            .chunk()
            .code
            .len()
            // Avoids panic when overflowing.
            .checked_sub(self.frame().ip)
            .is_some_and(|n| n > 0)
        {
            if self.tracing {
                if self.frame_idx() as isize != last_frame {
                    if self.frame_idx() == 0 {
                        println!("==========  main ==========");
                    } else {
                        println!("========== {} ==========", self.frame_func().name);
                    }
                    last_frame = self.frame_idx() as isize;
                }
                print!("          [");
                for val in &self.stack {
                    print!(" {} ", val);
                }
                println!("]");
                let func = self
                    .heap
                    .functions
                    .get(&self.frames[self.frames.len() - 1].func)
                    .expect("Frame function must be on the heap.")
                    .clone();
                func.chunk.disassemble_instruction(
                    // Pointer math to calculate offset from the start of the vec to cursor to reuse
                    // existing `Chunk::disassemble_instruction()` method.
                    // &mut (dbg!(self.frame().ip.offset_from(start)) as usize),
                    &mut self.frame().ip.clone(),
                    &mut self.heap,
                );
            }
            match OpCode::try_from(self.instr())
                .map_err(|_| RuntimeError::Other("Unknown OpCode.".to_owned()))?
            {
                OpCode::Constant => {
                    self.stack
                        .push(self.chunk().constants[self.instr_offset(1) as usize].clone());
                    self.move_cursor_n(2);
                }
                OpCode::True => {
                    self.stack.push(Value::Bool(true));
                    self.move_cursor();
                }
                OpCode::False => {
                    self.stack.push(Value::Bool(false));
                    self.move_cursor();
                }
                OpCode::Nil => {
                    self.stack.push(Value::Nil);
                    self.move_cursor();
                }
                OpCode::Negate => {
                    let val = match self.stack.pop() {
                        Some(v) => (-v)?,
                        None => {
                            return Err(VmError::RuntimeError(RuntimeError::Other(
                                "No value on the stack".to_owned(),
                            )));
                        }
                    };
                    self.stack.push(val);
                    self.move_cursor();
                }
                OpCode::Add => {
                    // We pop values in a backwards order - that's why we assign the first
                    // pop to v2 instead of v1. Same for all other binary operators.
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push(v1.add(v2, &mut self.heap)?);
                    self.move_cursor();
                }
                OpCode::Sub => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push((v1 - v2)?);
                    self.move_cursor();
                }
                OpCode::Mult => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push((v1 * v2)?);
                    self.move_cursor();
                }
                OpCode::Div => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push((v1 / v2)?);
                    self.move_cursor();
                }
                OpCode::Not => {
                    let Some(v) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push(!v);
                    self.move_cursor();
                }
                OpCode::Equal => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push(Value::Bool(v1 == v2));
                    self.move_cursor();
                }
                OpCode::Greater => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push(Value::Bool(v1 > v2));
                    self.move_cursor();
                }
                OpCode::Less => {
                    let Some(v2) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Some(v1) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    self.stack.push(Value::Bool(v1 < v2));
                    self.move_cursor();
                }
                OpCode::Print => {
                    match self.stack.pop() {
                        Some(v) => writeln!(self.writer, "{}", v.display(&self.heap))?,
                        None => writeln!(self.error_writer, "Nothing on the stack.")?,
                    }
                    self.move_cursor();
                }
                OpCode::Pop => {
                    self.stack.pop();
                    self.move_cursor();
                }
                OpCode::DefineGlobal => {
                    let Some(value) = self.stack.pop() else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No value on the stack".to_owned(),
                        )));
                    };
                    let Value::String(string_id) =
                        &self.chunk().constants[self.instr_offset(1) as usize].clone()
                    else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    let Some(ident) = self.heap.strings.get(string_id) else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    self.globals.insert(ident.clone(), value);
                    self.move_cursor_n(2);
                }
                OpCode::GetGlobal => {
                    let Value::String(string_id) =
                        &self.chunk().constants[self.instr_offset(1) as usize].clone()
                    else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    let Some(ident) = self.heap.strings.get(string_id) else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    let Some(value) = self.globals.get(ident) else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "No global variable with this identifier.".to_owned(),
                        )));
                    };
                    self.stack.push(value.clone());
                    self.move_cursor_n(2)
                }
                OpCode::SetGlobal => {
                    let Value::String(string_id) =
                        &self.chunk().constants[self.instr_offset(1) as usize]
                    else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    let Some(ident) = self.heap.strings.get(string_id) else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Unexpected identifier type".to_owned(),
                        )));
                    };
                    let Some(value) = self.stack.last() else {
                        return Err(VmError::RuntimeError(RuntimeError::StackEmpty));
                    };
                    self.globals.insert(ident.clone(), value.clone());
                    // match self.globals.insert(ident.clone(), value.clone()) {
                    //     Some(_) => {}
                    //     None => {
                    //         return Err(VmError::RuntimeError(RuntimeError::Other(
                    //             "Assigning an unknown variable.".to_owned(),
                    //         )));
                    //     }
                    // }
                    self.move_cursor_n(2);
                }
                OpCode::GetLocal => {
                    // It's important to access locals on the stack using the frame's slot offset.
                    let local =
                        &self.stack[self.frame().slot_offset + self.instr_offset(1) as usize];
                    self.stack.push(local.clone());
                    self.move_cursor_n(2);
                }
                OpCode::SetLocal => {
                    let Some(val) = self.stack.last() else {
                        return Err(VmError::RuntimeError(RuntimeError::StackEmpty));
                    };
                    // It's important to access locals on the stack using the frame's slot offset.
                    let idx = self.frame().slot_offset + self.instr_offset(1) as usize;
                    self.stack[idx] = val.clone();
                    self.move_cursor_n(2);
                }
                OpCode::GetUpvalue => {
                    let upv_idx = self.instr_offset(1);
                    let closure = self
                        .heap
                        .closures
                        .get(&self.frame().closure)
                        .expect("Closure must exist.");
                    let v = self
                        .heap
                        .upvalues
                        .get(&closure.upvalues[upv_idx as usize])
                        .expect("Upvalue must exist.");
                    self.stack.push(v.as_value().clone());
                    self.move_cursor_n(2);
                }
                OpCode::SetUpvalue => {
                    let upv_idx = self.instr_offset(1);
                    let closure = self
                        .heap
                        .closures
                        .get(&self.frame().closure)
                        .expect("Closure must exist.");
                    let val = self
                        .stack
                        .last()
                        .expect("Expect at least 1 value on the stack.")
                        .clone();
                    let upv_id = closure.upvalues[upv_idx as usize];
                    let upv = self
                        .heap
                        .upvalues
                        .get_mut(&upv_id)
                        .expect("Upvalue must exist.");
                    upv.set(val);
                    self.move_cursor_n(2);
                }
                OpCode::JumpIfFalse => {
                    let cond = match self.stack.last() {
                        Some(Value::Bool(cond)) => cond,
                        None => return Err(VmError::RuntimeError(RuntimeError::StackEmpty)),
                        Some(other) => {
                            return Err(VmError::RuntimeError(RuntimeError::Other(format!(
                                "Unexpected condition value on the stack. Expected bool, got {}",
                                other
                            ))));
                        }
                    };
                    if !cond {
                        let b1 = self.instr_offset(1);
                        let b2 = self.instr_offset(2);
                        let jump_count = u16::from_be_bytes([b1, b2]);
                        // `+2` to jump over the jump count and op code itself
                        self.move_cursor_n(jump_count as usize + 3);
                    } else {
                        // Jump over op code and jump count 2-bytes short value
                        self.move_cursor_n(3)
                    }
                }
                OpCode::Jump => {
                    let b1 = self.instr_offset(1);
                    let b2 = self.instr_offset(2);
                    let jump_count = u16::from_be_bytes([b1, b2]);
                    // `+ 2` to jump over the jump count itself
                    self.move_cursor_n(jump_count as usize + 3);
                }
                OpCode::Loop => {
                    let b1 = self.instr_offset(1);
                    let b2 = self.instr_offset(2);
                    let jump_count = u16::from_be_bytes([b1, b2]);
                    self.back_cursor_n(jump_count as usize);
                }
                OpCode::Call => {
                    let params_n = self.instr_offset(1) as usize;
                    // TODO: because of this method requiruing exclusive reference can't put it
                    // inside a block where the a reference is taken. Consider restructuring it.
                    self.move_cursor_n(2);

                    // TODO: can we avoid cloning here? If we borrow, then it's impossible to make
                    // an exclusive reference to self to mutate it (e.g. pop from the stack).
                    let callee = self.stack.iter().nth_back(params_n).cloned();
                    match callee {
                        Some(Value::Closure(closure_id)) => {
                            let closure = self
                                .heap
                                .closures
                                .get(&closure_id)
                                .expect("Closure must exist.");
                            let func = self
                                .heap
                                .functions
                                .get(&closure.func)
                                .expect("Function must exist.");
                            if func.arity != params_n {
                                return Err(VmError::RuntimeError(RuntimeError::Other(format!(
                                    "Incorrect number of function parameters. Expect {}, got {}",
                                    func.arity, params_n
                                ))));
                            }
                            // TODO: cap a call frame vec size and return an error if the call is too deep.
                            self.frames.push(CallFrame {
                                closure: closure_id,
                                func: closure.func,
                                ip: 0,
                                slot_offset: self.stack.len() - params_n - 1,
                            })
                        }
                        Some(Value::NativeFunction(id)) => {
                            let nfunc = self
                                .heap
                                .native_functions
                                .get(&id)
                                .expect("Native function must exist.");
                            if nfunc.arity != params_n {
                                return Err(VmError::RuntimeError(RuntimeError::Other(format!(
                                    "Incorrect number of function parameters. Expect {}, got {}",
                                    nfunc.arity, params_n
                                ))));
                            }
                            let mut params = Vec::with_capacity(params_n);
                            for _ in 0..params_n {
                                let Some(v) = self.stack.pop() else {
                                    return Err(VmError::RuntimeError(RuntimeError::StackEmpty));
                                };
                                params.push(v);
                            }
                            let res = (nfunc.function)(params.as_slice())
                                .expect("Native function must produce a result(?).");
                            self.stack.pop(); // pop the function name from the stack
                            self.stack.push(res); // put the final result on the stack
                        }
                        Some(v) => {
                            return Err(VmError::RuntimeError(
                                // TODO: change the passed string into this error
                                RuntimeError::UncallableType(format!("{:?}", v)),
                            ));
                        }
                        None => {
                            return Err(VmError::RuntimeError(RuntimeError::StackEmpty));
                        }
                    };
                }
                OpCode::Closure => {
                    let idx = self.instr_offset(1) as usize;
                    // TODO: any way to remove clone?
                    let Value::Function(func_id) = self.chunk().constants[idx] else {
                        panic!("Expected Value::Function.")
                    };
                    let Some(func) = self.heap.functions.get(&func_id) else {
                        return Err(VmError::RuntimeError(RuntimeError::Other(
                            "Expected function value type.".to_owned(),
                        )));
                    };
                    dbg!(&func.name);
                    let upvalues_count = self.instr_offset(2) as usize;
                    dbg!(upvalues_count);
                    let mut upvalues: Vec<Id<Upvalue>> = Vec::with_capacity(upvalues_count);
                    for i in (0..upvalues_count * 2).step_by(2) {
                        dbg!(&i);
                        let is_local = self.instr_offset(3 + i);
                        dbg!(&is_local);
                        let upv_idx = self.instr_offset(3 + i + 1) as usize;
                        dbg!(&upv_idx);
                        // Because the OpCode::Closure is executed at the end of the function
                        // definition, thus being the "current" function frame, the upvalue one
                        // level above is the value is the local variable at this point. So we can
                        // capture the upvalue simply by calculating its stack position using the
                        // current offset as we are 100% sure the value is on the stack at that point.
                        if is_local == 1 {
                            let offset = self.frame().slot_offset;
                            let loc = &mut self.stack[offset + upv_idx] as *mut Value;
                            // If there's already an existing open upvalue created by another
                            // closure targeting the same slot (local variable), reuse it instead of
                            // creating another upvalue so that changes made from one closure are
                            // visible to the other one.
                            if let Some(existing_obj_upvalue) =
                                self.open_upvalues.iter().find(|v| {
                                    // v.borrow().loc == loc
                                    let upv =
                                        self.heap.upvalues.get(v).expect("Upvalue must exist.");
                                    *upv == loc
                                })
                            {
                                upvalues.push(*existing_obj_upvalue)
                            } else {
                                let obj_upvalue = self.heap.upvalues.allocate(Upvalue::Stack(loc));
                                upvalues.push(obj_upvalue);
                                // Remember the opened upvalue.
                                self.open_upvalues.push(obj_upvalue)
                            }
                        } else {
                            // If the upvalue is outside the current function, then we clone a
                            // handle to it from the current closure upvalues.
                            let closure = self
                                .heap
                                .closures
                                .get(&self.frame().closure)
                                .expect("Closure must exist.");
                            upvalues.push(closure.upvalues[upv_idx]);
                        }
                    }
                    let closure_id = self.heap.closures.allocate(Closure {
                        func: func_id,
                        upvalues,
                    });
                    self.stack.push(Value::Closure(closure_id));
                    self.move_cursor_n(3 + upvalues_count * 2)
                }
                OpCode::CloseUpvalue => {
                    // PERF: if we close a single upvalue then the traversal over entire
                    // self.open_upvalues is wasteful.
                    self.close_upvalues(self.stack.len() - 1);
                    self.stack.pop();
                    self.move_cursor();
                }
                OpCode::Return => {
                    // Hold on to the result from the function.
                    let result = self
                        .stack
                        .pop()
                        .expect("Function must have a return value.");

                    self.close_upvalues(self.frame().slot_offset);

                    // Clean up the stack from the last function call.
                    self.stack.truncate(self.frame().slot_offset);

                    // Pop last stack frame. If empty, the execution is completed.
                    self.frames.pop();
                    if self.frames.is_empty() {
                        return Ok(());
                    }

                    self.stack.push(result);
                }
            }
        }

        Ok(())
    }

    fn move_cursor(&mut self) {
        self.frame_mut().ip += 1;
    }

    fn move_cursor_n(&mut self, n: usize) {
        self.frame_mut().ip += n;
    }

    fn back_cursor_n(&mut self, n: usize) {
        self.frame_mut().ip -= n;
    }

    fn close_upvalues(&mut self, top_slot: usize) {
        let top = &mut self.stack[top_slot] as *mut Value;
        let mut ids_to_remove = Vec::new();
        if !self.open_upvalues.is_empty() {
            for i in 0..self.open_upvalues.len() {
                let upv_id = self.open_upvalues[i];
                let upv = self
                    .heap
                    .upvalues
                    .get_mut(&upv_id)
                    .expect("Upvalue must exist.");
                if *upv > top {
                    match upv {
                        Upvalue::Heap(_) => {
                            panic!(
                                "Heap hoisted upvalue should've been popped from this vec already."
                            )
                        }
                        Upvalue::Stack(_) => {
                            upv.hoist_to_heap();
                            ids_to_remove.push(i)
                        }
                    }
                }
            }
        }
        // Reduce the amount of shifting by removing starting from the items closer to the end.
        // PERF: Shifts are still could impact the perfromance and using a different data structure
        // or use ordered inserts to the vector to avoid randomized removals in the middle of the vec.
        // But ordered inserts to the vec move shifts from removal to insert, so not much would be gained.
        // For now the current implementation is good enough.
        for i in ids_to_remove.iter().rev() {
            self.open_upvalues.remove(*i);
        }
    }

    fn gc_mark_roots(&mut self) {
        for val in &self.stack {
            // TODO: do we need to check if the object with this ID exists or it's to be
            // expected at that point? If we wouldn't call this fn from any other less expected
            // place than we can skip validation. Otherwise add it later.
            match val {
                Value::String(id) => self.heap.strings.mark(id),
                Value::Function(id) => self.heap.functions.mark(id),
                Value::Closure(id) => self.heap.closures.mark(id),
                Value::NativeFunction(id) => self.heap.native_functions.mark(id),
                Value::Upvalue(id) => self.heap.upvalues.mark(id),
                _ => {}
            }
        }

        for val in self.globals.values() {
            match val {
                Value::String(id) => self.heap.strings.mark(id),
                Value::Function(id) => self.heap.functions.mark(id),
                Value::Closure(id) => self.heap.closures.mark(id),
                Value::NativeFunction(id) => self.heap.native_functions.mark(id),
                Value::Upvalue(id) => self.heap.upvalues.mark(id),
                _ => {}
            }
        }

        for frame in &self.frames {
            self.heap.closures.mark(&frame.closure);
            self.heap.functions.mark(&frame.func);

            let closure = self
                .heap
                .closures
                .get(&frame.closure)
                .expect("Closure must exist.");
            for upv in &closure.upvalues {
                self.heap.upvalues.mark(upv);
            }
        }
    }

    fn instr(&self) -> u8 {
        self.frame_func().chunk.code[self.frame().ip]
    }

    fn instr_offset(&self, n: usize) -> u8 {
        self.frame_func().chunk.code[self.frame().ip + n]
    }
}

impl Default for Vm<io::Stdout> {
    fn default() -> Self {
        Self::new()
    }
}

struct CallFrame {
    closure: Id<Closure>,
    /// Cached function id from the closure to avoid having to look up closure first, then look up
    /// attached function.
    func: Id<Function>,
    /// Instruction index into func.chunk.code
    ip: usize,
    /// Stack offset where call frame's locals begin.
    slot_offset: usize,
}

impl CallFrame {
    fn new(closure: Id<Closure>, func: Id<Function>, slot_offset: usize) -> Self {
        Self {
            closure,
            func,
            ip: 0,
            slot_offset,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VmError {
    #[error("compile errors")]
    CompileErrors(Vec<CompileError>),
    #[error("runtime error")]
    RuntimeError(#[from] RuntimeError),
}

// TODO: show stack trace for runtime errors. Make it a struct like CompileError is, and store trace
// inside it.
// Ref: https://craftinginterpreters.com/calls-and-functions.html#printing-stack-traces
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("Operand must be a number.")]
    UnsupportedOperands,
    #[error("Type of '{0}' is uncallable.")]
    UncallableType(String),
    #[error(transparent)]
    IoError(#[from] io::Error),
    #[error("Stack is empty.")]
    StackEmpty,
    #[error("{0}")]
    Other(String),
}

// This allows to bubble up the io::Error without mapping where VmError is expected (e.g. `Vm::interpret()`).
impl From<io::Error> for VmError {
    fn from(value: io::Error) -> Self {
        Self::RuntimeError(RuntimeError::from(value))
    }
}

impl From<Vec<CompileError>> for VmError {
    fn from(err: Vec<CompileError>) -> Self {
        VmError::CompileErrors(err)
    }
}

fn clock(_args: &[Value]) -> Result<Value, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("Time went backwards")
        .as_secs_f64();
    Ok(Value::Number(now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn print_stmt() {
        let src = r#"print "my-string";"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"my-string\"\n");
    }

    #[test]
    fn print_expression_output() {
        let src = r#"print 1 + 2 * 3;"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "7.0\n");
    }

    #[test]
    fn multiple_statements() {
        let src = r#"
print 1 + 2 * 3;
print 2 + 3 * 4;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "7.0\n14.0\n");
    }

    #[test]
    fn capture_error() {
        let src = r#"1 + 1"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut errbuf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, &mut errbuf);
        vm.tracing = true;
        let _ = vm.interpret(src);
        assert_eq!(
            std::str::from_utf8(&errbuf).unwrap(),
            "[line 1] Error at '': Expect ';' at the end of the expression statement.\n"
        );
    }

    #[test]
    fn capture_multiple_errors() {
        let src = r#"
1 + (2 * 3;
2 + 4"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut errbuf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, &mut errbuf);
        vm.tracing = true;
        let _ = vm.interpret(src);
        assert_eq!(
            std::str::from_utf8(&errbuf).unwrap(),
            "[line 2] Error at ';': Expect ')' at the end of the grouping.\n[line 3] Error at '': Expect ';' at the end of the expression statement.\n"
        );
    }

    #[test]
    fn global_variable_declaration_sets_new_global() {
        let src = r#"var x = 1.0;"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        let _ = vm.interpret(src);
        assert_eq!(vm.globals.get("x"), Some(&Value::Number(1.0)));
    }

    #[test]
    fn global_variable_can_be_accessed_at_runtime() {
        let src = r#"
var x = 1.0;
print x;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        let _ = vm.interpret(src);
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "1.0\n");
    }

    #[test]
    fn global_variable_with_string_value_can_be_accessed_at_runtime() {
        let src = r#"
var beverage = "cafe au lait";
var breakfast = "beignets with " + beverage;
print breakfast;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        let _ = vm.interpret(src);
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"beignets with cafe au lait\"\n"
        );
    }

    #[test]
    fn global_variable_assignment() {
        let src = r#"
var x;
x = 42;
print x;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        let _ = vm.interpret(src);
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "42.0\n");
    }

    #[test]
    fn local_variable_read() {
        let src = r#"
var a = 0;
{
    var a = 1;
    print a;
}
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "1.0\n");
    }

    #[test]
    fn local_var_shadowing() {
        let src = r#"
{
  var a = "outer";
  {
    var a = "inner";
    print a;
  }
  print a;
}
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"inner\"\n\"outer\"\n");
    }

    #[test]
    fn local_var_shadowing_with_its_outer_value_as_initializer() {
        let src = r#"
        {
          var a = "outer";
          {
            var a = a;
            print a;
          }
        }
        "#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.enable_tracing();
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"outer\"\n");
    }

    // TODO: commenting out for now, fix later
    //
    // #[test]
    // fn catches_local_var_read_in_its_own_initializer_if_its_not_defined_yet() {
    //     let src = r#"
    //     {
    //       var a = a;
    //       print a;
    //     }
    //     "#;
    //     let mut buf: Vec<u8> = Vec::new();
    //     let mut errbuf: Vec<u8> = Vec::new();
    //     let mut vm = Vm::with_writers(&mut buf, &mut errbuf);
    //     vm.tracing = true;
    //     let _ = vm.interpret(src);
    //     assert_eq!(
    //         std::str::from_utf8(&errbuf).unwrap(),
    //         "[line 3] Error at 'a': Cannot use undeclared local.\n[line 4] Error at 'a': Cannot use undeclared local.\n"
    //     );
    // }

    #[test]
    fn if_stmt_jumps_over_then_if_false() {
        let src = r#"
if (false) print("condition was truthy");
print "prints no matter what";
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"prints no matter what\"\n"
        );
    }

    #[test]
    fn if_stmt_executes_then_branch_if_true() {
        let src = r#"
if (true) {
    print "condition was truthy";
} else {
    print "condition was falsy";
}
print "prints no matter what";
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"condition was truthy\"\n\"prints no matter what\"\n"
        );
    }

    #[test]
    fn if_stmt_executes_else_branch_if_false() {
        let src = r#"
if (false) {
    print "condition was truthy";
} else {
    print "condition was falsy";
}
print "prints no matter what";
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"condition was falsy\"\n\"prints no matter what\"\n"
        );
    }

    #[test]
    fn and_operator_shortcurcuits() {
        let src = r#"
print false and 1.0;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "false\n");
    }

    #[test]
    fn or_operator_shortcurcuits() {
        let src = r#"
print false or 1.0;
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "1.0\n");
    }

    #[test]
    fn local_mutable_from_inner_scopes() {
        let src = r#"
{
    var x = 0;
    {
        x = x + 1;
    }
    {
        x = x + 2;
    }
    print x;
}
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "3.0\n");
    }

    #[test]
    fn while_loop() {
        let src = r#"
{
    var i = 0;
    while (i <= 3) {
        print i;
        i = i + 1;
    }
}
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "0.0\n1.0\n2.0\n3.0\n");
    }

    #[test]
    fn for_loop() {
        let src = r#"
for (var i = 0; i < 5; i = i + 1) {
    print i;
}
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "0.0\n1.0\n2.0\n3.0\n4.0\n"
        );
    }

    #[test]
    fn func_call() {
        let src = r#"
fun foo() {
    print "in foo";
}

foo();
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"in foo\"\n");
    }

    #[test]
    fn func_call_with_parameter() {
        let src = r#"
fun hello(msg) {
    print msg;
}

hello("Hello Artem");
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"Hello Artem\"\n");
    }

    #[test]
    fn script_continues_after_func_call() {
        let src = r#"
fun say(msg) {
    print msg;
}

say("Hello Artem");
print "Hello World";
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"Hello Artem\"\n\"Hello World\"\n"
        );
    }

    #[test]
    fn return_value_from_function_is_put_on_the_stack() {
        let src = r#"
fun foo() {
    return "in foo";
}

print foo();
print "after foo";
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"in foo\"\n\"after foo\"\n"
        );
    }

    #[test]
    fn can_call_a_native_clock_function() {
        let src = r#"
print clock();
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        // "1" prefix will be valid for ~32 years.
        assert!(dbg!(std::str::from_utf8(&buf).unwrap()).starts_with("1"));
    }

    #[test]
    fn can_access_closed_over_variable_in_closure() {
        let src = r#"
fun outer() {
  var x = "outside";
  fun inner() {
    print x;
  }
  inner();
}
outer();
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"outside\"\n");
    }

    #[test]
    fn closure_global_var_shadowing() {
        let src = r#"
var x = "global";
fun outer() {
  var x = "outer";
  fun inner() {
    print x;
  }
  inner();
}
outer();
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"outer\"\n");
    }

    #[test]
    fn closure_holds_onto_variables_after_enclosing_fn_finished() {
        let src = r#"
fun outer() {
  var x = "outer";
  fun inner() {
    print x;
  }

  return inner;
}

var closure = outer();
closure();
"#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"outer\"\n");
    }

    #[test]
    fn closures_can_reassign_open_upvalues() {
        let src = r#"
    fun outer() {
      var x = "before";
      fun inner() {
        x = "assigned";
      }
      inner();
      print x;
    }
    outer();
    "#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(std::str::from_utf8(&buf).unwrap(), "\"assigned\"\n");
    }

    #[test]
    fn different_closures_generated_from_the_same_function_are_independent() {
        let src = r#"
    fun makeClosure(value) {
      fun closure() {
        print value;
      }
      return closure;
    }

    var doughnut = makeClosure("doughnut");
    var bagel = makeClosure("bagel");
    doughnut();
    bagel();
    "#;
        let mut buf: Vec<u8> = Vec::new();
        let mut vm = Vm::with_writers(&mut buf, io::stderr());
        vm.tracing = true;
        vm.interpret(src).unwrap();
        assert_eq!(
            std::str::from_utf8(&buf).unwrap(),
            "\"doughnut\"\n\"bagel\"\n"
        );
    }
}
