//! Components in the text format that attack the memory budget or the compiler.

use std::fmt::Write as _;

/// 16 core instances of one module. Each instance has a memory of `pages` pages, grows it by
/// `grow` pages, and writes to every 4 KiB page that it got.
pub fn memories(pages: u32, grow: u32) -> String {
    let instances = "(core instance (instantiate $m))".repeat(16);
    format!(
        "(component (core module $m
           (memory {pages})
           (func $start (local $at i32) (local $end i32)
             (drop (memory.grow (i32.const {grow})))
             (local.set $end (i32.mul (memory.size) (i32.const 65536)))
             (loop $next
               (i32.store8 (local.get $at) (i32.const 1))
               (local.set $at (i32.add (local.get $at) (i32.const 4096)))
               (br_if $next (i32.lt_u (local.get $at) (local.get $end)))))
           (start $start))
         {instances})"
    )
}

/// 8 tables of 30,000,000 elements, which a start function fills.
pub fn filled_tables() -> String {
    let tables = "(table 30000000 funcref)".repeat(8);
    let mut fill = String::new();
    for table in 0..8 {
        write!(
            fill,
            "(table.fill {table} (i32.const 0) (ref.null func) (i32.const 30000000))"
        )
        .unwrap();
    }
    format!(
        "(component (core module $m {tables} (func $start {fill}) (start $start))
         (core instance (instantiate $m)))"
    )
}

/// A memory of 20 MiB, and 8 empty tables that a start function grows by 1,250,000 elements each.
/// Four tables fit in what the memory leaves of 64 MiB.
pub fn memory_and_growing_tables() -> String {
    let tables = "(table 0 funcref)".repeat(8);
    let mut grow = String::new();
    for table in 0..8 {
        write!(
            grow,
            "(drop (table.grow {table} (ref.null func) (i32.const 1250000)))
             (table.fill {table} (i32.const 0) (ref.null func) (table.size {table}))"
        )
        .unwrap();
    }
    format!(
        "(component (core module $m (memory 320) {tables}
           (func $start
             (memory.fill (i32.const 0) (i32.const 1) (i32.const 20971520))
             {grow})
           (start $start))
         (core instance (instantiate $m)))"
    )
}

/// `functions` copies of a function with `blocks` blocks and `locals` locals. Each local gets its
/// own value. Each block may branch out early and otherwise adds 1 to a local, so each block's
/// end merges two values. With 20,000 blocks and locals this is the component of item 12, at the
/// same size.
pub fn blocks_and_locals(blocks: usize, locals: usize, functions: usize) -> String {
    let mut code = String::new();
    for local in 0..locals {
        write!(code, " i32.const {local} local.set {}", local + 1).unwrap();
    }
    for block in 0..blocks {
        let local = 1 + block % locals;
        write!(
            code,
            " block local.get {local} br_if 0
               local.get {local} i32.const 1 i32.add local.set {local} end"
        )
        .unwrap();
    }
    let locals = "(local i32)".repeat(locals);
    let functions: String = (0..functions)
        .map(|n| format!("(func (export \"{n:02}\") (param i32) {locals} {code})"))
        .collect();
    format!("(component (core module {functions}))")
}

/// One function whose `tables` branch tables each jump to any of `blocks` blocks, with every
/// local changed on the way, so that each jump merges every local.
pub fn branch_tables(blocks: usize, locals: usize, tables: usize) -> String {
    let mut code = String::new();
    for local in 1..=locals {
        write!(
            code,
            " local.get 0 i32.const {local} i32.add local.set {local}"
        )
        .unwrap();
    }
    code.push_str(&" block".repeat(blocks));
    let targets: String = (1..=blocks).map(|target| format!(" {target}")).collect();
    for table in 0..tables {
        let local = 1 + table % locals;
        write!(
            code,
            " block local.get {local} i32.const 1 i32.add local.set {local}
               local.get 0 br_table{targets} 0 end"
        )
        .unwrap();
    }
    for block in 0..blocks {
        let local = 1 + block % locals;
        write!(
            code,
            " end local.get {local} i32.const 3 i32.mul local.set {local}"
        )
        .unwrap();
    }
    code.push_str(" i32.const 0");
    for local in 1..=locals {
        write!(code, " local.get {local} i32.add").unwrap();
    }
    let locals = "(local i32)".repeat(locals);
    format!("(component (core module (func (param i32) (result i32) {locals} {code})))")
}

/// A function with 1000 blocks that each take and return `values` values, and no locals.
pub fn wide_blocks(values: usize) -> String {
    let types = " i32".repeat(values);
    let push = " local.get 0".repeat(values);
    let blocks = " block (type $wide) local.get 0 br_if 0 i32.const 1 i32.add end".repeat(1000);
    let add = " i32.add".repeat(values - 1);
    format!(
        "(component (core module (type $wide (func (param{types}) (result{types})))
           (func (param i32) (result i32) {push} {blocks} {add})))"
    )
}
