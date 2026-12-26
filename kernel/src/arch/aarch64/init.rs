use crate::{
    arch::{lcpu, serial},
    memory::PAGE_SIZE,
    sys::cpu::Cpu,
};

#[repr(C, align(4096))]
struct PerCpuPage([u8; PAGE_SIZE]);
static mut BSP_PERCPU: PerCpuPage = PerCpuPage([0; PAGE_SIZE]);

pub fn init_bootstrap_cpu() {
    let base = (&raw mut BSP_PERCPU).cast::<u8>();
    let cpu_ptr = base.cast::<Cpu>();

    unsafe {
        cpu_ptr.write(Cpu::new(cpu_ptr, 0));
        lcpu::set_cpu_local_base(base);
    };
}

pub fn init_percpu() {
    todo!()
}
