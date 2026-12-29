//! The caps that a component must pass before `wasmtime` compiles any of it.

use std::fmt;
use wasmparser::{BinaryReaderError, Parser, Payload};

// Among the components of `tools/addon-wasm-prototype/`, which hold whole SQL clients, the largest
// has 4,140,585 bytes, the largest function body 48,764 bytes, and the most locals are 270.
pub const COMPONENT_BYTES: usize = 4 << 20;
pub const BODY_BYTES: usize = 64 << 10;
pub const LOCALS: u64 = 1000;

#[derive(Debug, Default, Clone, Copy)]
pub struct Largest {
    pub body_bytes: usize,
    pub locals: u64,
}

#[derive(Debug)]
pub enum Refusal {
    ComponentBytes(usize),
    BodyBytes(usize),
    Locals(u64),
    Malformed(BinaryReaderError),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::ComponentBytes(n) => {
                write!(
                    f,
                    "the component has {n} bytes, over the cap of {COMPONENT_BYTES}"
                )
            }
            Refusal::BodyBytes(n) => {
                write!(
                    f,
                    "a function body has {n} bytes, over the cap of {BODY_BYTES}"
                )
            }
            Refusal::Locals(n) => {
                write!(f, "a function has {n} locals, over the cap of {LOCALS}")
            }
            Refusal::Malformed(e) => write!(f, "the component does not parse: {e}"),
        }
    }
}

impl From<BinaryReaderError> for Refusal {
    fn from(e: BinaryReaderError) -> Self {
        Refusal::Malformed(e)
    }
}

/// The largest function body and local count of every module in the component. `parse_all`
/// goes into nested modules and components.
pub fn largest(component: &[u8]) -> Result<Largest, BinaryReaderError> {
    let mut largest = Largest::default();
    for payload in Parser::new(0).parse_all(component) {
        if let Payload::CodeSectionEntry(body) = payload? {
            largest.body_bytes = largest.body_bytes.max(body.as_bytes().len());
            // One entry can declare up to 2^32 locals, so the sum is a u64.
            let mut locals = 0u64;
            for entry in body.get_locals_reader()? {
                locals += u64::from(entry?.0);
            }
            largest.locals = largest.locals.max(locals);
        }
    }
    Ok(largest)
}

pub fn check(component: &[u8]) -> Result<Largest, Refusal> {
    if component.len() > COMPONENT_BYTES {
        return Err(Refusal::ComponentBytes(component.len()));
    }
    let largest = largest(component)?;
    if largest.body_bytes > BODY_BYTES {
        return Err(Refusal::BodyBytes(largest.body_bytes));
    }
    if largest.locals > LOCALS {
        return Err(Refusal::Locals(largest.locals));
    }
    Ok(largest)
}
