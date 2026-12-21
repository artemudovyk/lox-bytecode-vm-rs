# Lox Bytecode VM in Rust

My take on the Crafting Interpreters clox stack-based bytecode virtual machine using Rust.

- Zero LLM-generated code.
- Stack-based virtual machine runtime that process compiled bytecode.
- Single-pass compiler: bytecode is emmited on the first pass of the compiler, similar how Lua compiler works.
- Pratt parser to parse expressions: works in single-pass mode as well - all expressions emit bytecode the moment it's parsed instead of constructing intermediate AST.
- Upvalue pattern for closures support inspired by Lua compiler.

Features:

- Flow control: `if`, `while`, `for(_;_;_)`.
- Global and local variables.
- Functions.
- Native functions.
- Closures.
