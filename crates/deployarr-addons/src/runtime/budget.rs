//! One budget for every memory and every table that a call creates.
//! `wasmtime`'s own `StoreLimits` caps each memory alone and does not count
//! tables.

use wasmtime::ResourceLimiter;

/// The bytes of every memory and table of one call together.
pub const CALL_BYTES: usize = 64 << 20;
const INSTANCES: usize = 32;
const MEMORIES: usize = 32;
const TABLES: usize = 32;
/// The bytes of one table element, as `ResourceLimiter::table_growing` says.
/// So the budget also caps the elements, at 8,388,608 on a 64-bit server.
const ELEMENT_BYTES: usize = size_of::<usize>();

#[derive(Default)]
pub struct Budget {
    /// The bytes granted so far. A table counts at its declared size, because
    /// the guest can fill it later.
    bytes: usize,
}

impl Budget {
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn grant(&mut self, bytes: usize) -> bool {
        let bytes = self.bytes.saturating_add(bytes);
        if bytes > CALL_BYTES {
            return false;
        }
        self.bytes = bytes;
        true
    }
}

impl ResourceLimiter for Budget {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(self.grant(desired.saturating_sub(current)))
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let elements = desired.saturating_sub(current);
        Ok(self.grant(elements.saturating_mul(ELEMENT_BYTES)))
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
