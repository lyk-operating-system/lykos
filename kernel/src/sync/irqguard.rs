use crate::arch::lcpu;

pub struct IrqGuard(bool);

impl IrqGuard {
    #[inline]
    pub fn new() -> Self {
        Self(lcpu::irq_save())
    }
}

impl Drop for IrqGuard {
    #[inline]
    fn drop(&mut self) {
        lcpu::irq_restore(self.0);
    }
}
