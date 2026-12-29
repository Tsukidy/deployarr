//! One budget for every memory and every table that a call creates. `wasmtime`'s own
//! `StoreLimits` caps each memory alone and does not count tables.

use wasmtime::{ResourceLimiter, Result};

pub const CALL_BYTES: usize = 64 << 20;
const INSTANCES: usize = 32;
const MEMORIES: usize = 32;
const TABLES: usize = 32;
/// As many elements as the bytes allow, so the bytes decide in the table attack.
const TABLE_ELEMENTS: usize = CALL_BYTES / ELEMENT_BYTES;
/// `ResourceLimiter::table_growing` documents one pointer for each element.
const ELEMENT_BYTES: usize = size_of::<usize>();

#[derive(Default)]
pub struct Budget {
    /// Bytes granted to memories and tables, at their declared size.
    pub used: usize,
    pub table_elements: usize,
    pub refusals: u32,
}

impl Budget {
    fn grant(&mut self, bytes: usize, elements: usize) -> bool {
        let used = self.used.saturating_add(bytes);
        let table_elements = self.table_elements.saturating_add(elements);
        if used > CALL_BYTES || table_elements > TABLE_ELEMENTS {
            self.refusals += 1;
            return false;
        }
        self.used = used;
        self.table_elements = table_elements;
        true
    }
}

impl ResourceLimiter for Budget {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> Result<bool> {
        Ok(self.grant(desired.saturating_sub(current), 0))
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> Result<bool> {
        let elements = desired.saturating_sub(current);
        Ok(self.grant(elements.saturating_mul(ELEMENT_BYTES), elements))
    }

    fn instances(&self) -> usize {
        INSTANCES
    }

    fn memories(&self) -> usize {
        MEMORIES
    }

    fn tables(&self) -> usize {
        TABLES
    }
}
