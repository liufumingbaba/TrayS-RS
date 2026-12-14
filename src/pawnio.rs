//! Native Rust FFI to WHQL-signed PawnIO (`PawnIOLib.dll`).
//! Automatically detects CPU vendor via CPUID:
//! - AMD Ryzen (Zen 1~5): loads signed `AMDFamily17.bin` and reads SMN `0x00059800` (Tctl/Tdie).
//! - Intel Core / Xeon  : loads signed `IntelMSR.bin` and reads MSR `0x1A2` (TjMax) + `0x1B1`/`0x19C`.

use std::ffi::{c_char, CString};
use windows::core::{s, w, HRESULT};
use windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

static AMD_FAMILY17_BLOB: &[u8] = include_bytes!("../assets/AMDFamily17.bin");
static INTEL_MSR_BLOB: &[u8] = include_bytes!("../assets/IntelMSR.bin");

const AMD_SMN_THM_TCON_CUR_TMP: u64 = 0x0005_9800;
const INTEL_MSR_TEMPERATURE_TARGET: u64 = 0x0000_01A2;
const INTEL_MSR_PACKAGE_THERM_STATUS: u64 = 0x0000_01B1;
const INTEL_MSR_IA32_THERM_STATUS: u64 = 0x0000_019C;

type FnPawnIoOpen = unsafe extern "system" fn(*mut HANDLE) -> HRESULT;
type FnPawnIoLoad = unsafe extern "system" fn(HANDLE, *const u8, usize) -> HRESULT;
type FnPawnIoExecute = unsafe extern "system" fn(
    HANDLE,
    *const c_char,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> HRESULT;
type FnPawnIoClose = unsafe extern "system" fn(HANDLE) -> HRESULT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CpuVendor {
    Amd,
    Intel,
    Other,
}

fn detect_cpu_vendor() -> CpuVendor {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::__cpuid;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::__cpuid;

        let res = __cpuid(0);
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&res.ebx.to_le_bytes());
        bytes[4..8].copy_from_slice(&res.edx.to_le_bytes());
        bytes[8..12].copy_from_slice(&res.ecx.to_le_bytes());
        match &bytes {
            b"AuthenticAMD" => CpuVendor::Amd,
            b"GenuineIntel" => CpuVendor::Intel,
            _ => CpuVendor::Other,
        }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        CpuVendor::Other
    }
}

pub struct PawnIoCpu {
    dll: HMODULE,
    handle: HANDLE,
    exec_fn: FnPawnIoExecute,
    close_fn: FnPawnIoClose,
    fn_name: CString,
    vendor: CpuVendor,
    intel_tj_max: i32,
}

unsafe impl Send for PawnIoCpu {}

impl PawnIoCpu {
    pub fn try_init() -> Option<Self> {
        let vendor = detect_cpu_vendor();
        let (blob, ioctl_name) = match vendor {
            CpuVendor::Amd => (AMD_FAMILY17_BLOB, "ioctl_read_smn"),
            CpuVendor::Intel => (INTEL_MSR_BLOB, "ioctl_read_msr"),
            CpuVendor::Other => return None,
        };

        unsafe {
            let dll = LoadLibraryW(w!("C:\\Program Files\\PawnIO\\PawnIOLib.dll"))
                .or_else(|_| LoadLibraryW(w!("PawnIOLib.dll")))
                .ok()?;

            let open_fn: FnPawnIoOpen = std::mem::transmute(GetProcAddress(dll, s!("pawnio_open"))?);
            let load_fn: FnPawnIoLoad = std::mem::transmute(GetProcAddress(dll, s!("pawnio_load"))?);
            let exec_fn: FnPawnIoExecute = std::mem::transmute(GetProcAddress(dll, s!("pawnio_execute"))?);
            let close_fn: FnPawnIoClose = std::mem::transmute(GetProcAddress(dll, s!("pawnio_close"))?);

            let mut handle = HANDLE::default();
            if open_fn(&mut handle).is_err() || handle.is_invalid() {
                let _ = FreeLibrary(dll);
                return None;
            }

            if load_fn(handle, blob.as_ptr(), blob.len()).is_err() {
                let _ = close_fn(handle);
                let _ = FreeLibrary(dll);
                return None;
            }

            let fn_name = CString::new(ioctl_name).ok()?;
            let mut inst = Self {
                dll,
                handle,
                exec_fn,
                close_fn,
                fn_name,
                vendor,
                intel_tj_max: 100,
            };

            if vendor == CpuVendor::Intel {
                if let Some(target_raw) = inst.exec_u64(INTEL_MSR_TEMPERATURE_TARGET) {
                    let tj = ((target_raw >> 16) & 0xFF) as i32;
                    if (50..=125).contains(&tj) {
                        inst.intel_tj_max = tj;
                    }
                }
            }

            if let Some(t) = inst.read_temp_c() {
                log::info!(
                    "{} initialized successfully (CPU Temp: {:.1}°C, TjMax: {}°C)",
                    inst.backend_label(),
                    t,
                    inst.intel_tj_max
                );
                Some(inst)
            } else {
                None
            }
        }
    }

    pub fn backend_label(&self) -> &'static str {
        match self.vendor {
            CpuVendor::Amd => "PawnIO Ryzen",
            CpuVendor::Intel => "PawnIO Intel MSR",
            CpuVendor::Other => "PawnIO",
        }
    }

    unsafe fn exec_u64(&self, reg: u64) -> Option<u64> {
        let in_buf = [reg];
        let mut out_buf = [0u64; 1];
        let mut ret_size: usize = 0;
        let hr = (self.exec_fn)(
            self.handle,
            self.fn_name.as_ptr(),
            in_buf.as_ptr(),
            1,
            out_buf.as_mut_ptr(),
            1,
            &mut ret_size,
        );
        if hr.is_err() || ret_size == 0 {
            None
        } else {
            Some(out_buf[0])
        }
    }

    pub fn read_temp_c(&self) -> Option<f32> {
        unsafe {
            match self.vendor {
                CpuVendor::Amd => {
                    let raw = self.exec_u64(AMD_SMN_THM_TCON_CUR_TMP)? as u32;
                    let mut temp = ((raw >> 21) & 0x7FF) as f32 * 0.125;
                    // Bit 19 indicates -49°C range offset on AMD Zen thermal sensor
                    if (raw & (1 << 19)) != 0 {
                        temp -= 49.0;
                    }
                    if (5.0..125.0).contains(&temp) {
                        Some(temp)
                    } else {
                        None
                    }
                }
                CpuVendor::Intel => {
                    // Prefer IA32_PACKAGE_THERM_STATUS (0x1B1); fallback to core IA32_THERM_STATUS (0x19C)
                    for &msr in &[INTEL_MSR_PACKAGE_THERM_STATUS, INTEL_MSR_IA32_THERM_STATUS] {
                        if let Some(val) = self.exec_u64(msr) {
                            let valid = (val & (1 << 31)) != 0 || msr == INTEL_MSR_PACKAGE_THERM_STATUS;
                            if valid {
                                let readout = ((val >> 16) & 0x7F) as i32;
                                let temp = (self.intel_tj_max - readout) as f32;
                                if (5.0..125.0).contains(&temp) {
                                    return Some(temp);
                                }
                            }
                        }
                    }
                    None
                }
                CpuVendor::Other => None,
            }
        }
    }
}

impl Drop for PawnIoCpu {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.close_fn)(self.handle);
            let _ = FreeLibrary(self.dll);
        }
    }
}
