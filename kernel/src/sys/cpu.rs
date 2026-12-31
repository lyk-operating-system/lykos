#[repr(C)]
pub struct Cpu {
    #[cfg(target_arch = "x86_64")]
    pub self_ptr: *mut Cpu,
    pub cpu_id: usize,
}

impl Cpu {
    pub const fn new(_self_ptr: *mut Cpu, cpu_id: usize) -> Self {
        Self {
            #[cfg(target_arch = "x86_64")]
            self_ptr: _self_ptr,
            cpu_id,
        }
    }
}
