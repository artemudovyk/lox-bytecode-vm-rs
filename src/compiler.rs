use std::mem;

use crate::{
    OpCode,
    lexer::{Keyword, Lexer, Literal, Token, TokenKind},
    memory::Heap,
    value::{Function, Value},
};

pub(crate) fn compile(src: &str, heap: &mut Heap) -> Result<Function, Vec<CompileError>> {
    let mut compiler = Compiler::new(src, heap);
    compiler.run()?;
    Ok(compiler.current.func)
}

// TODO: Shoved upvalues here as a temporary initial solution while working on closures. Refactor the return type.
// Probably better to return the entire compiler that will be dissected at the call site instead of this clunky
// return tuple.
//
// #[allow(clippy::result_large_err, clippy::type_complexity)]
// fn compile_func_with_lexer<'src>(
//     lexer: Lexer<'src>,
//     func_name: &str,
//     enclosing: *mut Compiler<'src>,
// ) -> Result<(Lexer<'src>, Vec<Upvalue>, Function), (Lexer<'src>, Vec<CompileError>)> {
//     let mut compiler = Compiler::with_lexer(lexer, func_name, enclosing);
//     match compiler.compile_func() {
//         Ok(f) => Ok((compiler.lexer, compiler.upvalues, f)),
//         Err(errs) => Err((compiler.lexer, errs)),
//     }
// }

struct FuncState<'src> {
    func: Function,
    func_type: FuncType,
    in_class: CurrentClass<'src>,
    in_var_decl: bool,
    in_func_decl: bool,
    // cur_func: Option<&'src str>,
    // TODO: no longer needed? Because first function in the Compiler is the global scope
    //
    /// `0` represents global scope. Everything else - local.
    scope_depth: usize,
    locals: Vec<Local<'src>>,
    upvalues: Vec<CompilerUpvalue>,
}

impl<'src> FuncState<'src> {
    fn new(name: &'src str, arity: usize, func_type: FuncType) -> Self {
        Self {
            func: Function::new(name.to_owned(), arity),
            func_type,
            in_class: CurrentClass::None,
            in_var_decl: false,
            in_func_decl: false,
            // cur_func: None,
            scope_depth: 0,
            // First slot in the locals vec is pre-allocated for VM-purposes. Empty name of the
            // local makes it impossible for the user to reference it.
            // TODO: think about the other way to make the first slot to be occupied.
            locals: vec![Local::new("", 0)],
            upvalues: Vec::new(),
        }
    }
}

#[allow(dead_code)]
pub(crate) struct Compiler<'src, 'heap> {
    current: FuncState<'src>,
    enclosing: Vec<FuncState<'src>>,
    lexer: Lexer<'src>,
    panic_mode: bool,
    errors: Vec<CompileError>,
    heap: &'heap mut Heap,
}

#[allow(dead_code)]
impl<'src, 'heap> Compiler<'src, 'heap> {
    pub fn new(src: &'src str, heap: &'heap mut Heap) -> Self {
        Self {
            current: FuncState::new("main", 0, FuncType::Script),
            enclosing: Vec::new(),
            lexer: Lexer::new(src),
            panic_mode: false,
            errors: Vec::new(),
            heap,
        }
    }

    fn run(&mut self) -> Result<(), Vec<CompileError>> {
        self.panic_mode = false;

        loop {
            match self.next_stmt() {
                Ok(Some(_)) => {}
                Ok(None) => {
                    break;
                }
                Err(e) => {
                    self.error(e);
                    self.sync_after_error();
                }
            }
        }

        if !self.errors.is_empty() {
            return Err(mem::take(&mut self.errors));
        }

        Ok(())
    }

    // TODO: hacky initial approach I did to include params parsing and emmiting them in the proper
    // scope and chunk. Improve later after there are some tests around function calls.
    #[allow(clippy::result_large_err)]
    fn compile_func(&mut self) -> Result<Function, Vec<CompileError>> {
        self.begin_scope();
        if let Err(e) =
            self.expect_token(TokenKind::LeftParen, "Expect a '(' after a function name.")
        {
            self.error(e);
        }
        while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
            let t = self.lexer.next_token();
            match t.kind {
                TokenKind::Ident => {
                    self.current
                        .locals
                        .push(Local::new(t.lexeme, self.current.scope_depth));
                    self.current.func.arity += 1;
                    if matches!(self.lexer.peek().kind, TokenKind::Ident) {
                        self.error(
                            self.new_compile_error(CompileErrorKind::MissingCommaBetweenParameters),
                        );
                    }
                }
                TokenKind::Comma => continue,
                _ => panic!("Unexpected token"),
            }
        }
        if let Err(e) = self.expect_token(
            TokenKind::RightParen,
            "Expect a closing ')' after function parameters list.",
        ) {
            self.error(e);
        }
        if let Err(e) = self.expect_token(
            TokenKind::LeftBrace,
            "Expect a '{' to indicate function block start.",
        ) {
            self.error(e);
        }
        self.block();
        // Implicit return from a function.
        if !self.current.func.chunk.at_return() {
            self.emit(OpCode::Nil);
            self.emit(OpCode::Return);
        }
        self.end_scope();

        if !self.errors.is_empty() {
            return Err(mem::take(&mut self.errors));
        }

        Ok(mem::take(&mut self.current.func))
    }

    fn error(&mut self, e: CompileError) {
        if self.panic_mode {
            return;
        }
        self.panic_mode = true;
        self.errors.push(e);
    }

    fn new_compile_error(&self, kind: CompileErrorKind) -> CompileError {
        CompileError {
            kind,
            line: self.current_line(),
            lexeme: self.prev_lexeme().unwrap_or("<unknown>").to_owned(),
        }
    }

    // TODO: I forgot why did I even put a bool return here. Some legacy from tree-walker most likely
    // - reevaluate. Something related to return value from the statement. And inner option to
    // indicate end of file when None.
    //
    /// Returns Ok(None) when reached end of file.
    pub fn next_stmt(&mut self) -> Result<Option<bool>, CompileError> {
        loop {
            match &self.lexer.peek().kind {
                TokenKind::Keyword(Keyword::Print) => {
                    self.lexer.advance(); // Consume `print` keyword
                    self.emit_expr(0)?;
                    self.expect_token(
                        TokenKind::Semicolon,
                        "Expect ';' at the end of the print statement.",
                    )?;
                    self.emit(OpCode::Print);
                    return Ok(Some(true));
                }
                TokenKind::Keyword(Keyword::Var) => {
                    self.lexer.advance(); // Consume `var` keyword
                    self.current.in_var_decl = true;
                    let ident = self.expect_token(TokenKind::Ident, "Expect identifier.")?;
                    match self.lexer.peek().kind {
                        TokenKind::Eq => {
                            self.lexer.advance();
                            self.emit_expr(0)?;
                        }
                        TokenKind::Semicolon => self.emit(OpCode::Nil),
                        _ => return Err(self.new_compile_error(CompileErrorKind::UnexpectedToken)),
                    };
                    self.expect_token(
                        TokenKind::Semicolon,
                        "Expect ';' at the end of a variable declaration.",
                    )?;
                    if self.current.scope_depth == 0 {
                        self.emit(OpCode::DefineGlobal);
                        let string_id = self.heap.strings.allocate(ident.lexeme.to_owned());
                        let idx = self.push_constant(Value::String(string_id));
                        self.emit(idx);
                    } else {
                        self.set_local(ident.lexeme)?;
                    }
                    self.current.in_var_decl = false;
                    return Ok(Some(true));
                }
                TokenKind::Keyword(Keyword::Return) => {
                    self.lexer.advance();
                    if matches!(self.current.func_type, FuncType::Script) {
                        return Err(
                            self.new_compile_error(CompileErrorKind::ReturnFromTopLevelNotAllowed)
                        );
                    }
                    match self.lexer.peek().kind {
                        TokenKind::Semicolon => {
                            self.lexer.advance();
                            self.emit(OpCode::Nil);
                            self.emit(OpCode::Return);
                            return Ok(Some(false));
                        }
                        _ => {
                            self.emit_expr(0)?;
                            self.expect_token(
                                TokenKind::Semicolon,
                                "Expect ';' at the end of the return statement.",
                            )?;
                            self.emit(OpCode::Return);
                            return Ok(Some(false));
                        }
                    }
                }
                TokenKind::Keyword(Keyword::If) => {
                    self.lexer.advance();

                    // Condition
                    self.expect_token(TokenKind::LeftParen, "Expect '(' before if condition.")?;
                    self.emit_expr(0)?;
                    self.expect_token(TokenKind::RightParen, "Expect ')' after if condition.")?;

                    // Then branch
                    let jump_if_false_code_start = self.init_jump(OpCode::JumpIfFalse, 0);
                    // Conditional jump does not pop value on the stack by default, but for if
                    // statement we need to pop it.
                    self.emit(OpCode::Pop);

                    self.next_stmt()?;

                    // Else branch. Always present, even if empty, to include OpCode::Pop for
                    // condition value on the stack no matter what.
                    // Add Jump offset before emitting else branch for truthy condition to not
                    // fall through to the else branch.
                    let jump_code_start = self.init_jump(OpCode::Jump, 1);

                    // It's important to place this before the OpCode::Pop as it will be the operation
                    // we will land on after the jump.
                    self.patch_jump(jump_if_false_code_start);

                    self.emit(OpCode::Pop);

                    if let TokenKind::Keyword(Keyword::Else) = self.lexer.peek().kind {
                        self.lexer.advance();
                        self.next_stmt()?;
                        self.patch_jump(jump_code_start);
                    }

                    return Ok(Some(true));
                }
                TokenKind::Keyword(Keyword::While) => {
                    self.lexer.advance();
                    let loop_start = self.init_loop();

                    // Condition
                    self.expect_token(TokenKind::LeftParen, "Expect '(' before while condition.")?;
                    self.emit_expr(0)?;
                    self.expect_token(TokenKind::RightParen, "Expect ')' after while condition.")?;

                    // Loop body
                    let jump = self.init_jump(OpCode::JumpIfFalse, 0);
                    self.emit(OpCode::Pop); // Pop condition from the stack
                    self.next_stmt()?;
                    self.emit_loop(loop_start);
                    self.patch_jump(jump);
                    self.emit(OpCode::Pop); // Pop condition from the stack
                    return Ok(Some(true));
                }
                TokenKind::Keyword(Keyword::For) => {
                    self.lexer.advance();

                    self.expect_token(TokenKind::LeftParen, "Expect '(' after 'for' keyword.")?;
                    // Initializer
                    // TODO: this is flaky because the code between begin and end scopes can bubble
                    // up an error that will lead to scope not properly closing?
                    // Think about a way to mitigate this. Maybe close scope during sync?
                    self.begin_scope();

                    match self.lexer.peek().kind {
                        TokenKind::Semicolon => {
                            self.lexer.advance();
                        }
                        _ => {
                            self.next_stmt()?;
                        }
                    }

                    // Condition
                    let cond_loop = self.init_loop();
                    // TODO: handle empty condition clause when we'll have a return statement
                    // working with functions to test it with.
                    self.emit_expr(0)?;
                    self.expect_token(
                        TokenKind::Semicolon,
                        "Expect ';' after for loop condition.",
                    )?;
                    let jump_if_false = self.init_jump(OpCode::JumpIfFalse, 0);
                    self.emit(OpCode::Pop); // Pop condition from the stack
                    // This will jump over increment that must be executed at the end of the loop.
                    // TODO: can be omitted if there's no increment at all.
                    let to_body_jump = self.init_jump(OpCode::Jump, 0);

                    // Increment
                    let mut incr_loop = None;
                    match self.lexer.peek().kind {
                        TokenKind::RightParen => {}
                        _ => {
                            incr_loop = Some(self.init_loop());
                            self.emit_expr(0)?;
                            self.emit(OpCode::Pop);
                            self.emit_loop(cond_loop);
                        }
                    }
                    self.expect_token(
                        TokenKind::RightParen,
                        "Expect ')' after for loop increment.",
                    )?;

                    // Body
                    self.patch_jump(to_body_jump);
                    self.next_stmt()?;
                    if let Some(v) = incr_loop {
                        self.emit_loop(v);
                    } else {
                        self.emit_loop(cond_loop);
                    }
                    self.patch_jump(jump_if_false);
                    self.emit(OpCode::Pop); // Pop condition from the stack

                    self.end_scope();
                    return Ok(Some(true));
                }
                TokenKind::LeftBrace => {
                    self.lexer.advance();
                    self.block();
                    // if self.scope_depth > 0 {
                    return Ok(Some(true));
                    // }
                    // self.begin_scope();
                    // continue;
                }
                TokenKind::Keyword(Keyword::Fun) => {
                    self.current.in_func_decl = true;
                    self.lexer.advance(); // step over `fun` keyword
                    let ident = self
                        .expect_token(TokenKind::Ident, "Expect identifier.")?
                        .lexeme;
                    self.parse_function(ident)?;
                    if self.current.scope_depth == 0 {
                        self.emit(OpCode::SetGlobal);
                        let string_id = self.heap.strings.allocate(ident.to_owned());
                        let idx = self.push_constant(Value::String(string_id));
                        self.emit(idx);
                    } else {
                        self.set_local(ident)?;
                    }
                    self.current.in_func_decl = false;
                    return Ok(Some(true));
                    // return Ok(Some(func));
                }
                // TokenKind::RightBrace => {
                //     self.end_scope();
                //     self.lexer.advance();
                // }
                // TokenKind::Keyword(Keyword::Class) => {
                //     self.lexer.advance(); // step over `class` keyword
                //     let ident = self
                //         .expect_token(TokenKind::Ident, "Expect class name identifier.")?
                //         .lexeme;
                //     self.in_class = CurrentClass::Class(ident);
                //
                //     let superclass = match self.lexer.peek().kind {
                //         TokenKind::Less => {
                //             self.lexer.advance();
                //             let sc_name = self
                //                 .expect_token(
                //                     TokenKind::Ident,
                //                     "Expect superclass name identifier.",
                //                 )?
                //                 .lexeme;
                //
                //             if ident == sc_name {
                //                 return Err(CompileError::InheritFromItselfNotAllowed);
                //             }
                //
                //             self.in_class = CurrentClass::Subclass(ident);
                //
                //             Some(sc_name)
                //         }
                //         _ => None,
                //     };
                //
                //     self.expect_token(TokenKind::LeftBrace, "Expect a '{' after the class name.")?;
                //     let methods = self.parse_block()?;
                //     self.in_class = CurrentClass::None;
                //     return Ok(Some(Stmt::ClassDecl {
                //         ident,
                //         methods,
                //         superclass,
                //     }));
                // }
                // Consume and ignore comments
                TokenKind::Comment => {
                    self.lexer.advance();
                    continue;
                }
                TokenKind::Eof => {
                    // TODO: removed after functions couldn't parse properly because of the unclosed
                    // scope until the run is finished because of how I've opened a scope while
                    // parsing parameters. Reevaluate how to better implement it later.
                    //
                    // if self.scope_depth > 0 {
                    //     return Err(self.new_compile_error(CompileErrorKind::UnclosedBlock {
                    //         line: self.current_line(),
                    //     }));
                    // }

                    // Implicit return if encountered end of file - only at the end of the main script.
                    if !self.current.func.chunk.at_return() {
                        self.emit(OpCode::Nil);
                        self.emit(OpCode::Return);
                    }
                    return Ok(None);
                }
                // Fallback to expression statement;
                _ => {
                    self.emit_expr(0)?;
                    self.expect_token(
                        TokenKind::Semicolon,
                        "Expect ';' at the end of the expression statement.",
                    )?;
                    self.emit(OpCode::Pop);
                    return Ok(Some(true));
                }
            }
        }
    }

    fn emit<T: Into<u8>>(&mut self, code: T) {
        self.current
            .func
            .chunk
            .push(code.into(), self.lexer.current_line());
    }

    /// Returns an index of the pushed constant.
    fn push_constant(&mut self, val: Value) -> u8 {
        self.current.func.chunk.push_constant(val)
    }

    fn emit_constant(&mut self, val: Value) {
        let idx = self.current.func.chunk.push_constant(val);
        self.emit(OpCode::Constant);
        self.emit(idx);
    }

    fn block(&mut self) {
        let mut errors = vec![];
        self.begin_scope();

        loop {
            match self.lexer.peek().kind {
                TokenKind::RightBrace | TokenKind::Eof => {
                    break;
                }
                TokenKind::Comment => {
                    self.lexer.advance();
                }
                _ => {
                    if let Err(err) = self.next_stmt() {
                        self.error(err);
                        self.sync_after_error();
                    }
                }
            }
        }

        if let Err(err) = self.expect_token(
            TokenKind::RightBrace,
            "Expect a closing bracket '}' at the end of the block.",
        ) {
            errors.push(err);
        }

        self.end_scope();
    }

    pub fn next_expr(&mut self) -> Result<Expr<'src>, CompileError> {
        self.expr_bp(0)
    }

    pub fn emit_expr(&mut self, min_bp: u8) -> Result<(), CompileError> {
        let token = self.lexer.next_token();
        match token.kind {
            TokenKind::Literal(literal) => match literal {
                Literal::Number(n) => self.emit_constant(Value::Number(n)),
                Literal::String { s, terminated } => {
                    if !terminated {
                        todo!("Handle unterminated string");
                    }
                    let string_id = self.heap.strings.allocate(s.to_owned());
                    self.emit_constant(Value::String(string_id));
                }
            },
            TokenKind::Ident => {
                // Check whether we are in global or local scope.
                if self.current.scope_depth == 0 {
                    match self.lexer.peek().kind {
                        TokenKind::Eq => {
                            self.lexer.advance(); // Consume `=`
                            self.emit_expr(0)?;
                            self.emit(OpCode::SetGlobal);
                            // PERF: wastes space if variable name already in the constant vec
                            let string_id = self.heap.strings.allocate(token.lexeme.to_owned());
                            let idx = self.push_constant(Value::String(string_id));
                            self.emit(idx);
                        }
                        _ => {
                            self.emit(OpCode::GetGlobal);
                            // PERF: wastes space if variable name already in the constant vec
                            let string_id = self.heap.strings.allocate(token.lexeme.to_owned());
                            let idx = self.push_constant(Value::String(string_id));
                            self.emit(idx);
                        }
                    }
                } else {
                    match self.lexer.peek().kind {
                        // Assign
                        TokenKind::Eq => {
                            self.lexer.advance(); // consume `=`
                            self.emit_expr(0)?;
                            // Determine whether it's a local, closure upvalue or global asignment
                            if self.current.in_var_decl
                                || self.resolve_local(token.lexeme).is_some()
                            {
                                self.set_local(token.lexeme)?;
                            } else if let Some(upv) = self.resolve_upvalue(token.lexeme, 0) {
                                self.emit(OpCode::SetUpvalue);
                                self.emit(upv);
                            } else {
                                self.emit(OpCode::SetGlobal);
                                // PERF: wastes space if variable name already in the constant vec
                                let string_id = self.heap.strings.allocate(token.lexeme.to_owned());
                                let global_idx = self.push_constant(Value::String(string_id));
                                self.emit(global_idx);
                            }
                        }
                        _ => {
                            // Determine whether it's a local, closure upvalue or global read
                            if let Some(local_idx) = self.resolve_local(token.lexeme) {
                                self.emit(OpCode::GetLocal);
                                self.emit(local_idx);
                            } else if let Some(upv) = self.resolve_upvalue(token.lexeme, 0) {
                                self.emit(OpCode::GetUpvalue);
                                self.emit(upv);
                            } else {
                                self.emit(OpCode::GetGlobal);
                                // PERF: wastes space if variable name already in the constant vec
                                let string_id = self.heap.strings.allocate(token.lexeme.to_owned());
                                let global_idx = self.push_constant(Value::String(string_id));
                                self.emit(global_idx);
                            }
                        }
                    }
                }

                // if self.scope_depth == 0 {
                //     match self.lexer.peek().kind {
                //         TokenKind::Eq => {
                //             self.lexer.advance(); // Consume `=`
                //             self.emit_expr(0)?;
                //             self.emit(OpCode::SetGlobal);
                //             // PERF: wastes space if variable name already in the constant vec
                //             let idx = self
                //                 .push_constant(Value::Obj(Obj::String(token.lexeme.to_owned())));
                //             self.emit(idx);
                //         }
                //         TokenKind::Semicolon => {
                //             self.emit(OpCode::Nil);
                //             self.emit(OpCode::SetGlobal);
                //             // PERF: wastes space if variable name already in the constant vec
                //             let idx = self
                //                 .push_constant(Value::Obj(Obj::String(token.lexeme.to_owned())));
                //             self.emit(idx);
                //             self.lexer.advance();
                //         }
                //         _ => {
                //             self.emit(dbg!(OpCode::GetGlobal));
                //             // PERF: wastes space if variable name already in the constant vec
                //             let idx = self
                //                 .push_constant(Value::Obj(Obj::String(token.lexeme.to_owned())));
                //             self.emit(dbg!(idx));
                //         }
                //     }
                // } else {
                //     match self.lexer.peek().kind {
                //         TokenKind::Eq => {
                //             self.lexer.advance(); // consume `=`
                //             self.emit_expr(0)?;
                //             self.add_local(token.lexeme)?;
                //         }
                //         TokenKind::Semicolon => {
                //             self.emit(OpCode::Nil);
                //             self.add_local(token.lexeme)?;
                //             self.lexer.advance();
                //         }
                //         _ => todo!("Get local"),
                //     }
                // }
            }
            TokenKind::Keyword(keyword) => match keyword {
                Keyword::True => self.emit(OpCode::True),
                Keyword::False => self.emit(OpCode::False),
                Keyword::Nil => self.emit(OpCode::Nil),
                _ => todo!("Handle other keywords."),
            },
            TokenKind::LeftParen => {
                self.emit_expr(0)?;
                self.expect_token(
                    TokenKind::RightParen,
                    "Expect ')' at the end of the grouping.",
                )?;
            }
            // Prefix ops
            _ if let Ok(op) = Op::try_from(&token)
                && let Some(bp) = op.prefix_bp()
                && let Some(op_code) = op.prefix_as_op_code() =>
            {
                self.emit_expr(bp)?;
                self.emit(op_code);
            }
            _ => return Err(self.new_compile_error(CompileErrorKind::UnexpectedToken)),
        }

        // let mut lhs = {
        //     if let Ok(atom) = Atom::try_from(&token) {
        //         Expr::Atom(atom)
        //         // TODO: change later to support non-constant atoms
        //         self.emit_constant(atom)
        //     } else if matches!(token.kind, TokenKind::Keyword(Keyword::This)) {
        //         if self.in_class.in_scope() {
        //             Expr::Atom(Atom::Ident {
        //                 name: "this",
        //                 // loc: Loc {
        //                 //     line: self.current_line(),
        //                 //     // TODO: placeholder
        //                 //     col: 0,
        //                 // },
        //             })
        //         } else {
        //             return Err(CompileError::InvalidThisUsage);
        //         }
        //     } else if matches!(token.kind, TokenKind::Keyword(Keyword::Super)) {
        //         match self.in_class {
        //             CurrentClass::Subclass(_) => {
        //                 match self.lexer.peek().kind {
        //                     TokenKind::Dot => Expr::Atom(Atom::Ident {
        //                         name: "super",
        //                         // loc: Loc {
        //                         //     line: self.current_line(),
        //                         //     // TODO: placeholder
        //                         //     col: 0,
        //                         // },
        //                     }),
        //                     _ => return Err(CompileError::SuperMustBeFollowedByGetExpression),
        //                 }
        //             }
        //             CurrentClass::Class(_) => {
        //                 return Err(CompileError::SuperInClassWithNoSuperclassNotAllowed);
        //             }
        //             CurrentClass::None => return Err(CompileError::SuperOutsideClassNotAllowed),
        //         }
        //     } else if token.unterminated() {
        //         return Err(CompileError::UnterminatedString {
        //             line: token.line,
        //             lexeme: token.lexeme.to_owned(),
        //         });
        //     } else if matches!(token.kind, TokenKind::LeftParen) {
        //         let members = self.emit_expr(0)?;
        //         {
        //             let t = self.lexer.next_token();
        //             if !matches!(t.kind, TokenKind::RightParen) {
        //                 return Err(CompileError::UnmatchedParen {
        //                     line: t.line,
        //                     lexeme: t.lexeme.to_owned(),
        //                 });
        //             }
        //         }
        //         Expr::Cons(Op::Group, vec![members])
        //     } else if let Ok(op) = Op::try_from(&token)
        //         && let Some(bp) = op.prefix_bp()
        //     {
        //         let rhs = self.emit_expr(bp)?;
        //         Expr::Cons(op, vec![rhs])
        //     } else {
        //         return Err(CompileError::UnexpectedToken {
        //             line: token.line,
        //             lexeme: token.lexeme.to_owned(),
        //         });
        //     }
        // };

        loop {
            let peeked = self.lexer.peek();

            if let Ok(op) = Op::try_from(peeked) {
                // Postfix ops
                if let Some(l_bp) = op.postfix_bp() {
                    if l_bp < min_bp {
                        break;
                    }
                    self.lexer.advance();
                    let mut args_n = 0;
                    if op == Op::Call {
                        while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
                            self.emit_expr(0)?;
                            args_n += 1;
                            // Step over comma.
                            if matches!(self.lexer.peek().kind, TokenKind::Comma) {
                                self.lexer.advance();
                                continue;
                            }
                            if args_n >= 255 {
                                return Err(
                                    self.new_compile_error(CompileErrorKind::TooManyArguments)
                                );
                            }
                        }
                        self.lexer.advance(); // step over right paren
                    };
                    match op {
                        Op::Call => {
                            self.emit(OpCode::Call);
                            self.emit(args_n as u8);
                        }
                        _ => unreachable!("The OpCode is not a postfix operator."),
                    }
                    // Continue to check the next operator
                    continue;
                }

                // Infix ops
                if let Some((l_bp, r_bp)) = op.infix_bp() {
                    // If the next operator's left binding power is less than minimum, it is not strong
                    // enough to bind the next atom, so we break out of the loop with everything
                    // emitted so far as a bytecode and give up the execution back to caller.
                    if l_bp < min_bp {
                        break;
                    }
                    // Otherwise, we advance with the rest of the expression.
                    self.lexer.advance();
                    let jump = match op {
                        Op::And => {
                            let jump = self.init_jump(OpCode::JumpIfFalse, 0);
                            self.emit(OpCode::Pop);
                            jump
                        }
                        Op::Or => {
                            // Set initial jump value as 3 because there is always one jump
                            // instruction + its 2-byte value. That way we do not need to patch it
                            // after emmiting a next jump.
                            self.init_jump(OpCode::JumpIfFalse, 3);
                            let jump = self.init_jump(OpCode::Jump, 0);
                            self.emit(OpCode::Pop);
                            jump
                        }
                        _ => 0,
                    };
                    self.emit_expr(r_bp)?;
                    match op {
                        Op::Add => self.emit(OpCode::Add),
                        Op::Minus => self.emit(OpCode::Sub),
                        Op::Mult => self.emit(OpCode::Mult),
                        Op::Div => self.emit(OpCode::Div),
                        Op::EqEq => self.emit(OpCode::Equal),
                        Op::NotEq => {
                            self.emit(OpCode::Equal);
                            self.emit(OpCode::Not);
                        }
                        Op::Greater => self.emit(OpCode::Greater),
                        Op::GreaterEq => {
                            self.emit(OpCode::Less);
                            self.emit(OpCode::Not);
                        }
                        Op::Less => self.emit(OpCode::Less),
                        Op::LessEq => {
                            self.emit(OpCode::Greater);
                            self.emit(OpCode::Not);
                        }
                        Op::And => self.patch_jump(jump),
                        Op::Or => self.patch_jump(jump),
                        _ => unreachable!(
                            "Operation should not be considered as infix or there's a bug."
                        ),
                    };
                    // Continue to check the next operator
                    continue;
                }
            } else if matches!(peeked.kind, TokenKind::RightParen)
                || peeked.is_eof()
                || matches!(peeked.kind, TokenKind::Comma)
            {
                break;
            }
            // else if matches!(peeked.kind, TokenKind::LeftParen) {
            //     // Parse a function call
            //     let mut args = vec![lhs];
            //     while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
            //         args.push(self.next_expr()?)
            //     }
            //     self.expect_token(TokenKind::RightParen)?;
            //     lhs = Expr::Cons(Op::Call, args)
            // }

            break;
        }

        Ok(())
    }

    fn begin_scope(&mut self) {
        self.current.scope_depth += 1;
    }

    fn end_scope(&mut self) {
        self.current.scope_depth -= 1;

        while let Some(local) = self
            .current
            .locals
            .pop_if(|v| v.depth > self.current.scope_depth)
        {
            if local.captured {
                self.emit(OpCode::CloseUpvalue)
            } else {
                self.emit(OpCode::Pop);
            }
        }
    }

    fn set_local(&mut self, name: &'src str) -> Result<(), CompileError> {
        if self.current.in_var_decl || self.current.in_func_decl {
            if self.current.locals.len() >= 256 {
                return Err(self.new_compile_error(CompileErrorKind::TooManyLocals));
            }
            if self
                .current
                .locals
                .iter()
                // Go backward and check all locals for up to scope of the potential local as all locals
                // in the vec are in order.
                .rev()
                .take_while(|v| v.depth >= self.current.scope_depth)
                .any(|local| local.name == name && local.depth == self.current.scope_depth)
            {
                return Err(self.new_compile_error(CompileErrorKind::LocalRedeclarationsNotAllowed));
            }

            self.current
                .locals
                .push(Local::new(name, self.current.scope_depth));
            self.emit(OpCode::SetLocal);
            self.emit((self.current.locals.len() - 1) as u8);

            Ok(())
        } else {
            if let Some((idx, _local)) = self
                .current
                .locals
                .iter()
                // Go backward and check all locals for up to scope of the potential local as all locals
                // in the vec are in order.
                .enumerate()
                .rev()
                .find(|(_, v)| v.name == name)
            {
                self.emit(OpCode::SetLocal);
                self.emit(idx as u8);
            } else {
                return Err(self.new_compile_error(CompileErrorKind::UndeclaredLocal));
            }

            Ok(())
        }
    }

    fn resolve_local(&self, name: &str) -> Option<u8> {
        // TODO: use take_while()? Probably not.
        //
        // self.locals always have depth > 0, so we will not hit global scope, and we
        // must follow all the way up the possible scope when resolving a local, so it
        // should be correct to just go in reverse.
        self.current
            .locals
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, local)| {
                if local.name == name {
                    Some(i as u8)
                } else {
                    None
                }
            })
    }

    // Returns an upvalue index.
    fn resolve_upvalue(&mut self, name: &str, lvl: usize) -> Option<u8> {
        let idx = self.enclosing.len() - 1 - lvl;
        if let Some(enclosing) = self.enclosing.get_mut(idx)
            // TODO: I believe it's required here, but did not think it through for 100%. Let's
            // leave it here for the moment.
            && !matches!(enclosing.func_type, FuncType::Script)
        {
            let v = enclosing
                .locals
                .iter()
                .enumerate()
                .rev()
                .find_map(|(i, local)| {
                    if local.name == name {
                        Some(i as u8)
                    } else {
                        None
                    }
                });
            if let Some(local) = v {
                enclosing.locals[local as usize].capture();
                return self.add_upvalue(local, true);
            } else if let Some(v) = self.resolve_upvalue(name, lvl + 1) {
                return self.add_upvalue(v, false);
            }
        }

        None
    }

    fn add_upvalue(&mut self, upvalue: u8, is_local: bool) -> Option<u8> {
        if self.current.upvalues.len() >= u8::MAX as usize {
            self.error(self.new_compile_error(CompileErrorKind::TooManyUpvalues));
            return None;
        }

        // Reuse already captured upvalues.
        if let Some(idx) = self.current.upvalues.iter().find_map(|v| {
            if v.is_local && v.idx == upvalue {
                Some(v.idx)
            } else {
                None
            }
        }) {
            return Some(idx);
        }

        self.current.upvalues.push(CompilerUpvalue {
            is_local,
            idx: upvalue,
        });

        Some(self.current.upvalues.len() as u8 - 1)
    }

    pub fn expr_bp(&mut self, min_bp: u8) -> Result<Expr<'src>, CompileError> {
        let mut lhs = {
            let token = self.lexer.next_token();
            if let Ok(atom) = Atom::try_from(&token) {
                Expr::Atom(atom)
            } else if matches!(token.kind, TokenKind::Keyword(Keyword::This)) {
                if self.current.in_class.in_scope() {
                    Expr::Atom(Atom::Ident {
                        name: "this",
                        // loc: Loc {
                        //     line: self.current_line(),
                        //     // TODO: placeholder
                        //     col: 0,
                        // },
                    })
                } else {
                    // return Err(CompileError::InvalidThisUsage);
                    todo!()
                }
            } else if matches!(token.kind, TokenKind::Keyword(Keyword::Super)) {
                match self.current.in_class {
                    CurrentClass::Subclass(_) => {
                        match self.lexer.peek().kind {
                            TokenKind::Dot => Expr::Atom(Atom::Ident {
                                name: "super",
                                // loc: Loc {
                                //     line: self.current_line(),
                                //     // TODO: placeholder
                                //     col: 0,
                                // },
                            }),
                            // _ => return Err(CompileError::SuperMustBeFollowedByGetExpression),
                            _ => todo!(),
                        }
                    }
                    CurrentClass::Class(_) => {
                        // return Err(CompileError::SuperInClassWithNoSuperclassNotAllowed);
                        todo!()
                    }
                    // CurrentClass::None => return Err(CompileError::SuperOutsideClassNotAllowed),
                    CurrentClass::None => todo!(),
                }
            } else if token.unterminated() {
                // return Err(CompileError::UnterminatedString {
                //     line: token.line,
                //     lexeme: token.lexeme.to_owned(),
                // });
                todo!()
            } else if matches!(token.kind, TokenKind::LeftParen) {
                let members = self.expr_bp(0)?;
                {
                    let t = self.lexer.next_token();
                    if !matches!(t.kind, TokenKind::RightParen) {
                        // return Err(CompileError::UnmatchedParen {
                        //     line: t.line,
                        //     lexeme: t.lexeme.to_owned(),
                        // });
                        todo!()
                    }
                }
                Expr::Cons(Op::Group, vec![members])
            } else if let Ok(op) = Op::try_from(&token)
                && let Some(bp) = op.prefix_bp()
            {
                let rhs = self.expr_bp(bp)?;
                Expr::Cons(op, vec![rhs])
            } else {
                // return Err(CompileError::UnexpectedToken {
                //     line: token.line,
                //     lexeme: token.lexeme.to_owned(),
                // });
                todo!()
            }
        };

        loop {
            let peeked = self.lexer.peek();
            if let Ok(op) = Op::try_from(peeked) {
                // TODO: continue from here. I work on property access.
                if let Some(l_bp) = op.postfix_bp() {
                    if l_bp < min_bp {
                        break;
                    }
                    self.lexer.advance();
                    lhs = match op {
                        // If a function call, parse all comma-separated arguments first
                        Op::Call => {
                            let mut args = vec![lhs]; // function name should be the first vec member
                            while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
                                args.push(self.next_expr()?);
                                if matches!(self.lexer.peek().kind, TokenKind::Comma) {
                                    self.lexer.advance(); // step over comma
                                    continue;
                                }
                                if args.len() >= 255 {
                                    // return Err(CompileError::TooManyArguments);
                                    todo!()
                                }
                            }
                            self.lexer.advance(); // step over right paren
                            Expr::Cons(Op::Call, args)
                        }
                        // Otherwise treat it like any other postfix operator
                        _ => Expr::Cons(op, vec![lhs]),
                    };
                    // Continue to check the next operator
                    continue;
                }

                if let Some((l_bp, r_bp)) = op.infix_bp() {
                    // If the next operator's left binding power is less than minimum, it is not strong
                    // enough to bind the next atom, so we break and return lhs we've built so far
                    if l_bp < min_bp {
                        break;
                    }
                    self.lexer.advance();
                    let rhs = self.expr_bp(r_bp)?;
                    // What is built so far
                    lhs = Expr::Cons(op, vec![lhs, rhs]);
                    // Continue to check the next operator
                    continue;
                }
            } else if matches!(peeked.kind, TokenKind::RightParen)
                || peeked.is_eof()
                || matches!(peeked.kind, TokenKind::Comma)
            {
                break;
            }
            // else if matches!(peeked.kind, TokenKind::LeftParen) {
            //     // Parse a function call
            //     let mut args = vec![lhs];
            //     while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
            //         args.push(self.next_expr()?)
            //     }
            //     self.expect_token(TokenKind::RightParen)?;
            //     lhs = Expr::Cons(Op::Call, args)
            // }

            break;
        }

        // Return what was built so far as lhs: if nothing was built in a loop above, then it will
        // be an atom found at the beginning of the function. Otherwise it will be constructed
        // expression for this subtree bound by binding power.
        Ok(lhs)
    }

    fn assert_semicolon(&mut self) {
        assert!(
            matches!(self.lexer.next_token().kind, TokenKind::Semicolon),
            "Expect ';' at the end of the statement."
        );
    }

    fn expect_token(
        &mut self,
        token_kind: TokenKind<'src>,
        msg: &str,
    ) -> Result<Token<'src>, CompileError> {
        let token = self.lexer.next_token();
        if token.kind != token_kind {
            return Err(CompileError {
                kind: CompileErrorKind::ExpectedTokenNotFound(msg.to_owned()),
                line: self.current_line(),
                lexeme: self.prev_lexeme().unwrap_or_default().to_owned(),
            });
        }
        Ok(token)
    }

    // fn parse_block(&mut self) -> Result<Vec<Stmt<'src>>, CompileError> {
    //     let mut statements = vec![];
    //     loop {
    //         match self.lexer.peek().kind {
    //             TokenKind::RightBrace => {
    //                 self.lexer.advance();
    //                 break;
    //             }
    //             // TODO: not sure about that, but I'll leave it here for a time being
    //             // need to think about a better way to check if block is properly closed
    //             TokenKind::Eof => {
    //                 // return Err(CompileError::UnclosedBlock {
    //                 //     line: self.current_line(),
    //                 // });
    //                 todo!()
    //             }
    //             TokenKind::Comment => {
    //                 self.lexer.advance();
    //             }
    //             // Treat all identifiers in the block as function declarations if we are inside the
    //             // class declaration.
    //             // TokenKind::Ident if self.in_class.in_scope() && self.cur_func.is_none() => {
    //             //     statements.push(self.parse_function()?)
    //             // }
    //             // _ => statements.push(
    //             //     self.next_stmt()?
    //             //         .expect("Statement is expected at this point"),
    //             // ),
    //             _ => todo!("Unhandled token kind while parsing block."),
    //         }
    //     }
    //     Ok(statements)
    // }

    fn parse_function(&mut self, ident: &'src str) -> Result<Function, CompileError> {
        // let (upvalues, func) = match compile_func_with_lexer(
        //     // Give the lexer so that the the compiler of the nested function can continue from the
        //     // current position and give back the updated one after it finishes.
        //     mem::replace(&mut self.lexer, Lexer::new("")),
        //     ident,
        //     self as *mut Compiler<'src>,
        // ) {
        //     Ok((lexer, upvalues, func)) => {
        //         self.lexer = lexer;
        //         (upvalues, func)
        //     }
        //     Err((lexer, mut errs)) => {
        //         // Take back the lexer
        //         self.lexer = lexer;
        //         let last = errs
        //             .pop()
        //             .expect("At least 1 error is guaranteed at this point.");
        //         // Emit the rest of the errors.
        //         for err in errs {
        //             self.error(err);
        //         }
        //         return Err(last);
        //     }
        // };
        // Init self.current with an empty FuncState and push the old current onto the enclosing stack.
        self.enclosing.push(mem::replace(
            &mut self.current,
            FuncState::new(ident, 0, FuncType::Function),
        ));

        self.begin_scope();
        if let Err(e) =
            self.expect_token(TokenKind::LeftParen, "Expect a '(' after a function name.")
        {
            self.error(e);
        }
        while !matches!(self.lexer.peek().kind, TokenKind::RightParen) {
            let t = self.lexer.next_token();
            match t.kind {
                TokenKind::Ident => {
                    self.current
                        .locals
                        .push(Local::new(t.lexeme, self.current.scope_depth));
                    self.current.func.arity += 1;
                    if matches!(self.lexer.peek().kind, TokenKind::Ident) {
                        self.error(
                            self.new_compile_error(CompileErrorKind::MissingCommaBetweenParameters),
                        );
                    }
                }
                TokenKind::Comma => continue,
                _ => panic!("Unexpected token"),
            }
        }
        if let Err(e) = self.expect_token(
            TokenKind::RightParen,
            "Expect a closing ')' after function parameters list.",
        ) {
            self.error(e);
        }
        if let Err(e) = self.expect_token(
            TokenKind::LeftBrace,
            "Expect a '{' to indicate function block start.",
        ) {
            self.error(e);
        }
        self.block();
        // Implicit return from a function.
        if !self.current.func.chunk.at_return() {
            self.emit(OpCode::Nil);
            self.emit(OpCode::Return);
        }
        self.end_scope();

        // TODO: do I need to return a resulting func? I do not do anything with it at the moment as
        // it turns out after refactoring.
        //
        // Take the resulting function from the current so we can return it, and place an enclosing
        // function back from the stack.
        let result_func = mem::replace(
            &mut self.current,
            self.enclosing
                .pop()
                .expect("Expect to have at least one enclosing function at that point"),
        );

        // Emit for VM to capture a resulting function as closure
        // TODO: most likely i do not need either a clone, or return a function from this or both,
        // or return an id to lookup it later. Cloning for now to remove an error.
        let func_id = self.heap.functions.allocate(result_func.func.clone());
        let idx = self.push_constant(Value::Function(func_id));
        self.emit(OpCode::Closure);
        self.emit(idx);

        // Emit upvalues len and each upvalue
        self.emit(result_func.upvalues.len() as u8);
        if !result_func.upvalues.is_empty() {
            #[allow(clippy::needless_range_loop)]
            for i in 0..result_func.upvalues.len() {
                self.emit(if result_func.upvalues[i].is_local {
                    1
                } else {
                    0
                });
                self.emit(result_func.upvalues[i].idx);
            }
        }

        // Ok(mem::take(&mut self.current.func))
        // if self.in_class.in_scope()
        //     && self.cur_func.is_some_and(|f| f == "init")
        //     && body.iter().any(|stmt| match stmt {
        //         Stmt::Return(Some(Expr::Atom(Atom::Nil))) => false,
        //         Stmt::Return(Some(_)) => true,
        //         _ => false,
        //     })
        // {
        //     return Err(CompileError {
        //         kind: CompileErrorKind::InvalidInitializerReturn,
        //         line: self.current_line(),
        //         lexeme: self.prev_lexeme().unwrap_or("<unknown>").to_owned(),
        //     });
        // }
        // Ok((ident, upvalues, func))

        Ok(result_func.func)
    }

    pub fn current_line(&self) -> usize {
        self.lexer.current_line()
    }

    pub fn prev_lexeme(&self) -> Option<&'src str> {
        self.lexer.prev_lexeme()
    }

    // Looks for the place where the next statement should start to avoid parsing the rest of the
    // statement when the error occurs and continue from the possible healthy point.
    // That way we do not report unnecessary errors that were most likely caused by the previous
    // error in the statement.
    fn sync_after_error(&mut self) {
        // Cleanup
        self.current.in_var_decl = false;
        self.panic_mode = false;

        if self.prev_lexeme() == Some(";") {
            return;
        }

        loop {
            let token = self.lexer.next_token();
            match &token.kind {
                TokenKind::Eof
                | TokenKind::Semicolon
                | TokenKind::Keyword(Keyword::Var)
                | TokenKind::Keyword(Keyword::Fun)
                | TokenKind::Keyword(Keyword::Class)
                | TokenKind::Keyword(Keyword::For)
                | TokenKind::Keyword(Keyword::If)
                | TokenKind::Keyword(Keyword::While)
                | TokenKind::Keyword(Keyword::Print)
                | TokenKind::Keyword(Keyword::Return) => {
                    return;
                }
                TokenKind::RightBrace => {
                    // Cleanup scope if the error was propagated while parsing some kind of block or
                    // for loop with the initializer.
                    self.end_scope();
                    return;
                }
                _ => continue,
            }
        }
    }

    /// Takes a jump type to make, e.g. JumpIfFalse or Jump, and returns the index of the short
    /// value to patch later after the branch bytecode were emitted.
    fn init_jump(&mut self, t: OpCode, initial: u8) -> usize {
        if !matches!(t, OpCode::Jump | OpCode::JumpIfFalse) {
            panic!(
                "Incorrect jump type provided. This is an error of compiler internal implementation."
            )
        }

        self.emit(t);
        // 2-byte placeholder
        self.emit(0);
        self.emit(initial);

        self.current.func.chunk.code.len() - 2
    }

    /// `start` - start of the short (2-byte) value that represents a jump value that will be
    /// modified.
    fn patch_jump(&mut self, start: usize) {
        let len = self.current.func.chunk.code.len() - start - 2;
        if len > u16::MAX as usize {
            panic!("Can't jump that long.")
        }
        let [b1, b2] = (len as u16).to_be_bytes();
        self.current.func.chunk.code[start] = b1;
        self.current.func.chunk.code[start + 1] = b2;
    }

    fn init_loop(&mut self) -> usize {
        self.current.func.chunk.code.len()
    }

    /// `start` - start of the short (2-byte) value that represents a jump value that will be
    /// modified.
    fn emit_loop(&mut self, start: usize) {
        let len = self.current.func.chunk.code.len() - start;
        if len > u16::MAX as usize {
            panic!("Can't jump that long.")
        }
        let [b1, b2] = (len as u16).to_be_bytes();
        self.emit(OpCode::Loop);
        self.emit(b1);
        self.emit(b2);
    }
}

pub(crate) struct Local<'src> {
    name: &'src str,
    depth: usize,
    captured: bool,
}

impl<'src> Local<'src> {
    fn new(name: &'src str, depth: usize) -> Self {
        Self {
            name,
            depth,
            captured: false,
        }
    }

    fn capture(&mut self) {
        self.captured = true;
    }
}

enum FuncType {
    /// Represents an implicit "main" function the global scope is wrapped in.
    Script,
    /// Any explicit function in the code.
    Function,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt<'src> {
    Expr(Expr<'src>),
    Print(Expr<'src>),
    Var {
        name: &'src str,
        init_val: Expr<'src>,
    },
    Block(Vec<Stmt<'src>>),
    If {
        condition: Expr<'src>,
        stmt: Box<Stmt<'src>>,
        else_stmt: Option<Box<Stmt<'src>>>,
    },
    While {
        condition: Expr<'src>,
        body: Box<Stmt<'src>>,
    },
    For {
        initializer: Option<Box<Stmt<'src>>>,
        condition: Expr<'src>,
        increment: Option<Expr<'src>>,
        body: Box<Stmt<'src>>,
    },
    Return(Option<Expr<'src>>),
    FunDecl {
        ident: &'src str,
        parameters: Vec<&'src str>,
        body: Vec<Stmt<'src>>,
    },
    ClassDecl {
        ident: &'src str,
        superclass: Option<&'src str>,
        methods: Vec<Stmt<'src>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr<'src> {
    Atom(Atom<'src>),
    Cons(Op, Vec<Expr<'src>>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Atom<'src> {
    Number(f64),
    String(&'src str),
    Bool(bool),
    Nil,
    Ident {
        name: &'src str,
        // loc: Loc
    },
}

impl<'src> TryFrom<&Token<'src>> for Atom<'src> {
    type Error = ();

    fn try_from(value: &Token<'src>) -> Result<Self, Self::Error> {
        match value.kind {
            TokenKind::Literal(Literal::Number(n)) => Ok(Atom::Number(n)),
            TokenKind::Literal(Literal::String { s, terminated }) => {
                if terminated {
                    Ok(Atom::String(s))
                } else {
                    Err(())
                }
            }
            TokenKind::Keyword(Keyword::True) => Ok(Atom::Bool(true)),
            TokenKind::Keyword(Keyword::False) => Ok(Atom::Bool(false)),
            TokenKind::Keyword(Keyword::Nil) => Ok(Atom::Nil),
            TokenKind::Ident => Ok(Atom::Ident {
                name: value.lexeme,
                // loc: Loc {
                //     line: value.line,
                //     col: value.col,
                // },
            }),
            _ => Err(()),
        }
    }
}

impl<'src> TryFrom<Token<'src>> for Atom<'src> {
    type Error = ();

    fn try_from(value: Token<'src>) -> Result<Self, Self::Error> {
        Self::try_from(&value)
    }
}

#[derive(Debug, Clone)]
struct CompilerUpvalue {
    is_local: bool,
    idx: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Add,
    Mult,
    Div,
    Group,
    Bang,
    Minus,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    EqEq,
    NotEq,
    Assign,
    And,
    Or,
    Call,
    Dot,
}

impl Op {
    fn infix_bp(&self) -> Option<(u8, u8)> {
        match self {
            Self::Assign => Some((2, 1)),
            Self::Or => Some((3, 2)),
            Self::And => Some((5, 4)),
            Self::Less
            | Self::LessEq
            | Self::Greater
            | Self::GreaterEq
            | Self::EqEq
            | Self::NotEq => Some((6, 7)),
            Self::Add | Self::Minus => Some((8, 9)),
            Self::Mult | Self::Div => Some((10, 11)),
            Self::Dot => Some((30, 29)),
            _ => None,
        }
    }

    fn prefix_bp(&self) -> Option<u8> {
        match self {
            Self::Bang => Some(20),
            Self::Minus => Some(20),
            _ => None,
        }
    }

    fn postfix_bp(&self) -> Option<u8> {
        match self {
            Self::Call => Some(20),
            _ => None,
        }
    }

    fn prefix_as_op_code(&self) -> Option<OpCode> {
        match self {
            Self::Minus => Some(OpCode::Negate),
            Self::Bang => Some(OpCode::Not),
            _ => None,
        }
    }
}

impl<'src> TryFrom<&Token<'src>> for Op {
    type Error = ();

    fn try_from(value: &Token) -> Result<Self, Self::Error> {
        match value.kind {
            TokenKind::Plus => Ok(Op::Add),
            TokenKind::Star => Ok(Op::Mult),
            TokenKind::Bang => Ok(Op::Bang),
            TokenKind::Minus => Ok(Op::Minus),
            TokenKind::Slash => Ok(Op::Div),
            TokenKind::Less => Ok(Op::Less),
            TokenKind::LessEqual => Ok(Op::LessEq),
            TokenKind::Greater => Ok(Op::Greater),
            TokenKind::GreaterEqual => Ok(Op::GreaterEq),
            TokenKind::EqEq => Ok(Op::EqEq),
            TokenKind::BangEq => Ok(Op::NotEq),
            TokenKind::Eq => Ok(Op::Assign),
            TokenKind::Keyword(Keyword::And) => Ok(Op::And),
            TokenKind::Keyword(Keyword::Or) => Ok(Op::Or),
            TokenKind::LeftParen => Ok(Op::Call),
            TokenKind::Dot => Ok(Op::Dot),
            _ => Err(()),
        }
    }
}

impl<'src> TryFrom<Token<'src>> for Op {
    type Error = ();

    fn try_from(value: Token) -> Result<Self, Self::Error> {
        Self::try_from(&value)
    }
}

#[allow(dead_code)]
enum CurrentClass<'src> {
    Class(&'src str),
    Subclass(&'src str),
    None,
}

impl<'src> CurrentClass<'src> {
    fn in_scope(&self) -> bool {
        match self {
            Self::Class(_) | Self::Subclass(_) => true,
            Self::None => false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("[line {line}] Error at '{lexeme}': {kind}")]
pub struct CompileError {
    kind: CompileErrorKind,
    line: usize,
    lexeme: String,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CompileErrorOld {
    #[error("[line {line}] Error at '{lexeme}': Expect expression.")]
    UnexpectedToken { line: usize, lexeme: String },
    #[error("[line {line}] Error at '{lexeme}'. Expect ')'.")]
    UnmatchedParen { line: usize, lexeme: String },
    #[error("[line {line}] Error at '{lexeme}'. Unterminated string.")]
    UnterminatedString { line: usize, lexeme: String },
    // TODO: somewhat collides with UnexpectedToken - think about a better name for both
    // I want for this error message
    #[error("{0}")]
    ExpectedTokenNotFound(String),
    #[error("[line {line}] Error at end: Expect '}}'.")]
    UnclosedBlock { line: usize },
    #[error("[line {line}] Expected statement after if condition.")]
    EmptyIfStatement { line: usize },
    #[error("[line {line}] Expected statement after while condition.")]
    EmptyWhileStatement { line: usize },
    #[error("Too many arguments. Functions can't have more than 255 arguments.")]
    TooManyArguments,
    #[error("Missing comma between parameters in function declaration.")]
    MissingCommaBetweenParameters,
    #[error("Can't use 'this' outside of a class.")]
    InvalidThisUsage,
    #[error("Can't return a value from an initializer.")]
    InvalidInitializerReturn,
    #[error("A class can't inherit from itself.")]
    InheritFromItselfNotAllowed,
    #[error("Can't use 'super' in a class with no superclass.")]
    SuperInClassWithNoSuperclassNotAllowed,
    #[error("Can't use 'super' outside of a class.")]
    SuperOutsideClassNotAllowed,
    #[error("'super' must be followed by get expression.")]
    SuperMustBeFollowedByGetExpression,
}

#[derive(Debug, thiserror::Error)]
pub enum CompileErrorKind {
    #[error("Expect expression.")]
    UnexpectedToken,
    #[error("Unmatched paren.")]
    UnmatchedParen,
    #[error("Unterminated string.")]
    UnterminatedString,
    // TODO: somewhat collides with UnexpectedToken - think about a better name for both
    // I want for this error message
    #[error("{0}")]
    ExpectedTokenNotFound(String),
    #[error("[line {line}] Error at end: Expect '}}'.")]
    UnclosedBlock { line: usize },
    #[error("[line {line}] Expected statement after if condition.")]
    EmptyIfStatement { line: usize },
    #[error("[line {line}] Expected statement after while condition.")]
    EmptyWhileStatement { line: usize },
    #[error("Too many arguments. Functions can't have more than 255 arguments.")]
    TooManyArguments,
    #[error("Missing comma between parameters in function declaration.")]
    MissingCommaBetweenParameters,
    #[error("Can't use 'this' outside of a class.")]
    InvalidThisUsage,
    #[error("Can't return a value from an initializer.")]
    InvalidInitializerReturn,
    #[error("A class can't inherit from itself.")]
    InheritFromItselfNotAllowed,
    #[error("Can't use 'super' in a class with no superclass.")]
    SuperInClassWithNoSuperclassNotAllowed,
    #[error("Can't use 'super' outside of a class.")]
    SuperOutsideClassNotAllowed,
    #[error("'super' must be followed by get expression.")]
    SuperMustBeFollowedByGetExpression,
    #[error("Too many local variables.")]
    TooManyLocals,
    #[error("Too many upvalues trying to be captured in the closure.")]
    TooManyUpvalues,
    #[error("Redeclaration of local variables are not allowed.")]
    LocalRedeclarationsNotAllowed,
    #[error("Cannot use undeclared local.")]
    UndeclaredLocal,
    #[error("Return from top-level not allowed.")]
    ReturnFromTopLevelNotAllowed,
}

// #[derive(Debug, thiserror::Error)]
// pub struct CompileErrorNew {
//     line: usize,
//     kind: CompileErrorKind,
// }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_simple_expression() {
        let src = "1 + 2;";
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_ADD
0005 | OP_POP
0006 | OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn emits_correct_lines() {
        let src = r#"
1 + 2;
3 - 4;
        "#;
        let func = compile(src, &mut Heap::new()).unwrap();
        // TODO: this bytecode needs to split statements
        let expected = r#"
0000 2 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_ADD
0005 | OP_POP
0006 3 OP_CONSTANT [2] 3.0
0008 | OP_CONSTANT [3] 4.0
0010 | OP_SUBTRACT
0011 | OP_POP
0012 4 OP_NIL
0013 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn compiles_subtract_and_unary_negation() {
        let src = r#"-1;
10 - 5;
        "#;
        let func = compile(src, &mut Heap::new()).unwrap();
        // TODO: this bytecode needs to split statements
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_NEGATE
0003 | OP_POP
0004 2 OP_CONSTANT [1] 10.0
0006 | OP_CONSTANT [2] 5.0
0008 | OP_SUBTRACT
0009 | OP_POP
0010 3 OP_NIL
0011 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn multiple_operations_in_expression() {
        let src = r#"1 + 2 + 3 - 4;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_ADD
0005 | OP_CONSTANT [2] 3.0
0007 | OP_ADD
0008 | OP_CONSTANT [3] 4.0
0010 | OP_SUBTRACT
0011 | OP_POP
0012 | OP_NIL
0013 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn lower_precedence_op_before_higher_precedence() {
        let src = r#"1 + 2 * 3;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_CONSTANT [2] 3.0
0006 | OP_MULTIPLY
0007 | OP_ADD
0008 | OP_POP
0009 | OP_NIL
0010 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn grouping_takes_precedence() {
        let src = r#"(1 + 2) * 3;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_ADD
0005 | OP_CONSTANT [2] 3.0
0007 | OP_MULTIPLY
0008 | OP_POP
0009 | OP_NIL
0010 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn division() {
        let src = r#"4 / 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 4.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_DIVIDE
0005 | OP_POP
0006 | OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn return_statement() {
        let src = r#"1 + 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_ADD
0005 | OP_POP
0006 | OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn return_bool() {
        let src = r#"false;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_FALSE
0001 | OP_POP
0002 | OP_NIL
0003 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);

        let src = r#"true;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_TRUE
0001 | OP_POP
0002 | OP_NIL
0003 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn return_nil() {
        let src = r#"nil;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_NIL
0001 | OP_POP
0002 | OP_NIL
0003 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn not() {
        let src = r#"!true;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_TRUE
0001 | OP_NOT
0002 | OP_POP
0003 | OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn eq() {
        let src = r#"true == false;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_TRUE
0001 | OP_FALSE
0002 | OP_EQUAL
0003 | OP_POP
0004 | OP_NIL
0005 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn not_eq() {
        let src = r#"true != false;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_TRUE
0001 | OP_FALSE
0002 | OP_EQUAL
0003 | OP_NOT
0004 | OP_POP
0005 | OP_NIL
0006 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn greater() {
        let src = r#"1 > 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_GREATER
0005 | OP_POP
0006 | OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn greater_eq() {
        let src = r#"1 >= 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_LESS
0005 | OP_NOT
0006 | OP_POP
0007 | OP_NIL
0008 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn less() {
        let src = r#"1 < 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_LESS
0005 | OP_POP
0006 | OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn less_eq() {
        let src = r#"1 <= 2;"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_CONSTANT [1] 2.0
0004 | OP_GREATER
0005 | OP_NOT
0006 | OP_POP
0007 | OP_NIL
0008 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn combo_of_arithmetic_and_comparison_operators() {
        let src = r#"!(5 - 4 > 3 * 2 == !nil);"#;
        let func = compile(src, &mut Heap::new()).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 5.0
0002 | OP_CONSTANT [1] 4.0
0004 | OP_SUBTRACT
0005 | OP_CONSTANT [2] 3.0
0007 | OP_CONSTANT [3] 2.0
0009 | OP_MULTIPLY
0010 | OP_GREATER
0011 | OP_NIL
0012 | OP_NOT
0013 | OP_EQUAL
0014 | OP_NOT
0015 | OP_POP
0016 | OP_NIL
0017 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn string() {
        let src = r#""string";"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] "string"
0002 | OP_POP
0003 | OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn print_stmt() {
        let src = r#"print "my-string";"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] "my-string"
0002 | OP_PRINT
0003 | OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn global_var_declaration_with_init_value() {
        let src = r#"var x = 1.0;"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_CONSTANT [0] 1.0
0002 | OP_DEFINE_GLOBAL "x"
0004 | OP_NIL
0005 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn global_var_declaration_without_init_value() {
        let src = r#"var x;"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_NIL
0001 | OP_DEFINE_GLOBAL "x"
0003 | OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn global_var_read() {
        let src = r#"
var x;
print x;
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_NIL
0001 | OP_DEFINE_GLOBAL "x"
0003 3 OP_GET_GLOBAL "x"
0005 | OP_PRINT
0006 4 OP_NIL
0007 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn global_var_assignment() {
        let src = r#"
var x;
x = 1;
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_NIL
0001 | OP_DEFINE_GLOBAL "x"
0003 3 OP_CONSTANT [1] 1.0
0005 | OP_SET_GLOBAL "x"
0007 | OP_POP
0008 4 OP_NIL
0009 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn local_variable() {
        let src = r#"
var a;

{
    var b;
}
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_NIL
0001 | OP_DEFINE_GLOBAL "a"
0003 5 OP_NIL
0004 | OP_SET_LOCAL [1]
0006 6 OP_POP
0007 7 OP_NIL
0008 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn local_variable_with_initializer() {
        let src = r#"
var a;

{
    var b = 1;
}
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_NIL
0001 | OP_DEFINE_GLOBAL "a"
0003 5 OP_CONSTANT [1] 1.0
0005 | OP_SET_LOCAL [1]
0007 6 OP_POP
0008 7 OP_NIL
0009 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn if_stmt() {
        let src = r#"if (true) print("condition was truthy");"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_TRUE
0001 | OP_JUMP_IF_FALSE 7
0004 | OP_POP
0005 | OP_CONSTANT [0] "condition was truthy"
0007 | OP_PRINT
0008 | OP_JUMP 1
0011 | OP_POP
0012 | OP_NIL
0013 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn if_stmt_block_then_branch() {
        let src = r#"
if (true) {
    print "condition was truthy";
    print "second print";
}
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_TRUE
0001 | OP_JUMP_IF_FALSE 10
0004 | OP_POP
0005 3 OP_CONSTANT [0] "condition was truthy"
0007 | OP_PRINT
0008 4 OP_CONSTANT [1] "second print"
0010 | OP_PRINT
0011 5 OP_JUMP 1
0014 | OP_POP
0015 6 OP_NIL
0016 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    // 0000 2 OP_TRUE
    // 0001 | OP_JUMP_IF_FALSE 10
    // 0002 --- byte <== jump_if_false_code_start
    // 0003 --- byte
    // 0004 | OP_POP
    // 0005 3 OP_CONSTANT [0] "condition was truthy"
    // 0006 --- byte
    // 0007 | OP_PRINT
    // 0008 4 OP_CONSTANT [1] "second print"
    // 0009 --- byte
    // 0010 | OP_PRINT
    // 0011 6 OP_JUMP 1
    // 0012 --- byte <== jump_code_start
    // 0013 --- byte
    // 0014 | OP_POP <== TARGET JUMP IF FALSE
    // 0015 EMPTY <== TARGET JUMP = +1

    #[test]
    fn if_stmt_with_else_branch() {
        let src = r#"
if (false) {
    print "condition was truthy";
} else {
    print "condition was falsy";
}
print "prints no matter what";
    "#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_FALSE
0001 | OP_JUMP_IF_FALSE 7
0004 | OP_POP
0005 3 OP_CONSTANT [0] "condition was truthy"
0007 | OP_PRINT
0008 4 OP_JUMP 4
0011 | OP_POP
0012 5 OP_CONSTANT [1] "condition was falsy"
0014 | OP_PRINT
0015 7 OP_CONSTANT [2] "prints no matter what"
0017 | OP_PRINT
0018 8 OP_NIL
0019 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn and_operator() {
        let src = r#"false and true;"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_FALSE
0001 | OP_JUMP_IF_FALSE 2
0004 | OP_POP
0005 | OP_TRUE
0006 | OP_POP
0007 | OP_NIL
0008 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(format!("{}", func.chunk), expected);
    }

    #[test]
    fn or_operator() {
        let src = r#"false or true;"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 1 OP_FALSE
0001 | OP_JUMP_IF_FALSE 3
0004 | OP_JUMP 2
0007 | OP_POP
0008 | OP_TRUE
0009 | OP_POP
0010 | OP_NIL
0011 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn while_loop() {
        let src = r#"
while (true) {
    print "infinite";
}
        "#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_TRUE
0001 | OP_JUMP_IF_FALSE 7
0004 | OP_POP
0005 3 OP_CONSTANT [0] "infinite"
0007 | OP_PRINT
0008 4 OP_LOOP 8
0011 | OP_POP
0012 5 OP_NIL
0013 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn for_loop() {
        let src = r#"
for (var i = 0; i < 10; i = i + 1) {
    print i;
}
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();

        // NOTE: Got confused for a second why two OP_POP required at the end of the expected
        // bytecode. First is expected to pop the condition from the stack, but the next one is
        // required to pop the local from the stack we put in the for loop initializer.
        let expected = r#"
0000 2 OP_CONSTANT [0] 0.0
0002 | OP_SET_LOCAL [1]
0004 | OP_GET_LOCAL [1]
0006 | OP_CONSTANT [1] 10.0
0008 | OP_LESS
0009 | OP_JUMP_IF_FALSE 21
0012 | OP_POP
0013 | OP_JUMP 11
0016 | OP_GET_LOCAL [1]
0018 | OP_CONSTANT [2] 1.0
0020 | OP_ADD
0021 | OP_SET_LOCAL [1]
0023 | OP_POP
0024 | OP_LOOP 20
0027 3 OP_GET_LOCAL [1]
0029 | OP_PRINT
0030 4 OP_LOOP 14
0033 | OP_POP
0034 | OP_POP
0035 5 OP_NIL
0036 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn func_declaration() {
        let src = r#"
fun foo() {
    print "in foo";
}
"#;
        // main chunk
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 4 OP_CLOSURE [0] <fun foo> 0
0003 | OP_SET_GLOBAL "foo"
0005 5 OP_NIL
0006 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);

        // foo() chunk
        let Value::Function(func_id) = &func.chunk.constants[0] else {
            panic!("Unexpected foo type");
        };
        let foo = heap.functions.get(func_id).unwrap().clone();
        let expected_foo = r#"
0000 3 OP_CONSTANT [0] "in foo"
0002 | OP_PRINT
0003 4 OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(foo.chunk.fmt_to_string(&mut heap).unwrap(), expected_foo);
    }

    #[test]
    fn func_call_without_parameters() {
        let src = r#"
fun foo() {
    print "in foo";
}

foo();
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 4 OP_CLOSURE [0] <fun foo> 0
0003 | OP_SET_GLOBAL "foo"
0005 6 OP_GET_GLOBAL "foo"
0007 | OP_CALL 0
0009 | OP_POP
0010 7 OP_NIL
0011 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn func_call_with_parameters() {
        let src = r#"
fun hello(msg) {
    print "Hello " + msg;
}

hello("Artem");
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 4 OP_CLOSURE [0] <fun hello> 0
0003 | OP_SET_GLOBAL "hello"
0005 6 OP_GET_GLOBAL "hello"
0007 | OP_CONSTANT [3] "Artem"
0009 | OP_CALL 1
0011 | OP_POP
0012 7 OP_NIL
0013 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn main_always_return_implicit_nil() {
        let src = r#"
print "Hello World";
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_CONSTANT [0] "Hello World"
0002 | OP_PRINT
0003 3 OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);
    }

    #[test]
    fn func_declaration_with_explicit_return() {
        let src = r#"
fun foo() {
    print "in foo";
    return false;
}
"#;
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected_foo = r#"
0000 3 OP_CONSTANT [0] "in foo"
0002 | OP_PRINT
0003 4 OP_FALSE
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        let Value::Function(func_id) = &func.chunk.constants[0] else {
            panic!("Unexpected value type");
        };
        let foo = heap.functions.get(func_id).unwrap().clone();
        assert_eq!(foo.chunk.fmt_to_string(&mut heap).unwrap(), expected_foo);
    }

    #[test]
    fn func_declaration_with_explicit_return_in_branch_and_implicit_at_the_end() {
        let src = r#"
fun foo() {
    print "in foo";
    if (false) {
        return false;
    }
}
"#;
        // main chunk
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected_foo = r#"
0000 3 OP_CONSTANT [0] "in foo"
0002 | OP_PRINT
0003 4 OP_FALSE
0004 | OP_JUMP_IF_FALSE 6
0007 | OP_POP
0008 5 OP_FALSE
0009 | OP_RETURN
0010 6 OP_JUMP 1
0013 | OP_POP
0014 7 OP_NIL
0015 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        let Value::Function(func_id) = &func.chunk.constants[0] else {
            panic!("Unexpected value type");
        };
        let closure = heap.functions.get(func_id).unwrap().clone();
        assert_eq!(
            closure.chunk.fmt_to_string(&mut heap).unwrap(),
            expected_foo
        );
    }

    #[test]
    fn return_in_main_not_allowed() {
        let src = r#"
var x = 0;
return x;
"#;

        let mut heap = Heap::new();
        let Err(errs) = compile(src, &mut heap) else {
            panic!("Expected compile error.")
        };
        assert!(matches!(
            errs[0],
            CompileError {
                kind: CompileErrorKind::ReturnFromTopLevelNotAllowed,
                ..
            }
        ));
    }

    #[test]
    fn closure() {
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
        // main chunk
        let mut heap = Heap::new();
        let func = compile(src, &mut heap).unwrap();
        let expected = r#"
0000 2 OP_CONSTANT [0] "global"
0002 | OP_DEFINE_GLOBAL "x"
0004 9 OP_CLOSURE [2] <fun outer> 0
0007 | OP_SET_GLOBAL "outer"
0009 10 OP_GET_GLOBAL "outer"
0011 | OP_CALL 0
0013 | OP_POP
0014 11 OP_NIL
0015 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(func.chunk.fmt_to_string(&mut heap).unwrap(), expected);

        // makeClosure
        let Value::Function(func_id) = dbg!(&func.chunk.constants[2]) else {
            panic!("Unexpected value type");
        };
        let outer = heap.functions.get(func_id).unwrap().clone();
        let expected_outer = r#"
0000 4 OP_CONSTANT [0] "outer"
0002 | OP_SET_LOCAL [1]
0004 7 OP_CLOSURE [1] <fun inner> 1
0007 |                local 1
0009 | OP_SET_LOCAL [2]
0011 8 OP_GET_LOCAL [2]
0013 | OP_CALL 0
0015 | OP_POP
0016 9 OP_POP
0017 | OP_CLOSE_UPVALUE
0018 | OP_NIL
0019 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(
            outer.chunk.fmt_to_string(&mut heap).unwrap(),
            expected_outer
        );

        // closure
        let Value::Function(func_id) = &outer.chunk.constants[1] else {
            panic!("Unexpected value type");
        };
        let inner = heap.functions.get(func_id).unwrap().clone();
        let expected_inner = r#"
0000 6 OP_GET_UPVALUE [0]
0002 | OP_PRINT
0003 7 OP_NIL
0004 | OP_RETURN
"#
        .strip_prefix("\n")
        .unwrap();
        assert_eq!(
            inner.chunk.fmt_to_string(&mut heap).unwrap(),
            expected_inner
        );
    }
}
