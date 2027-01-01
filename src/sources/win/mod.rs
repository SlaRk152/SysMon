//! Windows-специфичные источники: NVML (NVIDIA), LibreHardwareMonitor/OpenHardwareMonitor (WMI),
//! HWiNFO (shared memory), PawnIO (CPU: MSR/SMN; Super I/O материнки: LpcIO), батарея, D3DKMT (GPU любого производителя),
//! ADLX (AMD GPU), IGCL (Intel GPU), SMART дисков, сеть по процессам (ETW).

use super::Source;

pub mod acer;
pub mod battery;
pub mod d3dkmt;
pub mod hwinfo;
pub mod lhm;
pub mod netproc;
pub mod adlx;
pub mod igcl;
pub mod vendor_gpu;
pub mod nvml;
pub mod pawnio;
pub mod perf;
pub mod smart;

pub fn all() -> Vec<Box<dyn Source>> {
    vec![nvml::create(), d3dkmt::create(), adlx::create(), igcl::create(), perf::create(), pawnio::create(), pawnio::superio::create(), acer::create(), lhm::create(), hwinfo::create(), battery::create(), smart::create(), netproc::create()]
}
