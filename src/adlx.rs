//! Native Rust FFI bindings for AMD ADLX (`amdadlx64.dll`).
//! Uses official AMD ADLX C ABI vtable layouts so modern Radeon GPUs
//! (including RDNA 4 / RX 9070 GRE) report accurate GPU temperature, hotspot,
//! usage, VRAM, power, and fan speed in user-mode without any kernel driver.

use std::ffi::{c_char, c_double, c_int, c_long, c_void, CStr};
use std::ptr;
use windows::core::{s, w};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type AdlxResult = c_int;
const ADLX_OK: AdlxResult = 0;

#[repr(C)]
struct IAdlxSystem {
    vtbl: *const IAdlxSystemVtbl,
}

#[repr(C)]
struct IAdlxSystemVtbl {
    get_hybrid_graphics_type: *const c_void,
    get_gpus: unsafe extern "system" fn(*mut IAdlxSystem, *mut *mut IAdlxGpuList) -> AdlxResult,
    query_interface: *const c_void,
    get_displays_services: *const c_void,
    get_desktops_services: *const c_void,
    get_gpus_changed_handling: *const c_void,
    enable_log: *const c_void,
    get_3d_settings_services: *const c_void,
    get_gpu_tuning_services: *const c_void,
    get_performance_monitoring_services: unsafe extern "system" fn(
        *mut IAdlxSystem,
        *mut *mut IAdlxPerfServices,
    ) -> AdlxResult,
    total_system_ram: *const c_void,
    get_i2c: *const c_void,
}

#[repr(C)]
struct IAdlxGpuList {
    vtbl: *const IAdlxGpuListVtbl,
}

#[repr(C)]
struct IAdlxGpuListVtbl {
    acquire: unsafe extern "system" fn(*mut IAdlxGpuList) -> c_long,
    release: unsafe extern "system" fn(*mut IAdlxGpuList) -> c_long,
    query_interface: *const c_void,
    size: unsafe extern "system" fn(*mut IAdlxGpuList) -> u32,
    empty: *const c_void,
    begin: *const c_void,
    end: *const c_void,
    at: *const c_void,
    clear: *const c_void,
    remove_back: *const c_void,
    add_back: *const c_void,
    at_gpu_list: unsafe extern "system" fn(*mut IAdlxGpuList, u32, *mut *mut IAdlxGpu) -> AdlxResult,
    add_back_gpu_list: *const c_void,
}

#[repr(C)]
struct IAdlxGpu {
    vtbl: *const IAdlxGpuVtbl,
}

#[repr(C)]
struct IAdlxGpuVtbl {
    acquire: unsafe extern "system" fn(*mut IAdlxGpu) -> c_long,
    release: unsafe extern "system" fn(*mut IAdlxGpu) -> c_long,
    query_interface: *const c_void,
    vendor_id: *const c_void,
    asic_family_type: *const c_void,
    gpu_type: *const c_void,
    is_external: *const c_void,
    name: unsafe extern "system" fn(*mut IAdlxGpu, *mut *const c_char) -> AdlxResult,
}

#[repr(C)]
struct IAdlxPerfServices {
    vtbl: *const IAdlxPerfServicesVtbl,
}

#[repr(C)]
struct IAdlxPerfServicesVtbl {
    acquire: unsafe extern "system" fn(*mut IAdlxPerfServices) -> c_long,
    release: unsafe extern "system" fn(*mut IAdlxPerfServices) -> c_long,
    query_interface: *const c_void,
    get_sampling_interval_range: *const c_void,
    set_sampling_interval: *const c_void,
    get_sampling_interval: *const c_void,
    get_max_history_size_range: *const c_void,
    set_max_history_size: *const c_void,
    get_max_history_size: *const c_void,
    clear_history: *const c_void,
    get_current_history_size: *const c_void,
    start_tracking: *const c_void,
    stop_tracking: *const c_void,
    get_all_metrics_history: *const c_void,
    get_gpu_metrics_history: *const c_void,
    get_system_metrics_history: *const c_void,
    get_fps_history: *const c_void,
    get_current_all_metrics: *const c_void,
    get_current_gpu_metrics: unsafe extern "system" fn(
        *mut IAdlxPerfServices,
        *mut IAdlxGpu,
        *mut *mut IAdlxGpuMetrics,
    ) -> AdlxResult,
    get_current_system_metrics: *const c_void,
    get_current_fps: *const c_void,
    get_supported_gpu_metrics: *const c_void,
    get_supported_system_metrics: *const c_void,
}

#[repr(C)]
struct IAdlxGpuMetrics {
    vtbl: *const IAdlxGpuMetricsVtbl,
}

#[repr(C)]
struct IAdlxGpuMetricsVtbl {
    acquire: unsafe extern "system" fn(*mut IAdlxGpuMetrics) -> c_long,
    release: unsafe extern "system" fn(*mut IAdlxGpuMetrics) -> c_long,
    query_interface: *const c_void,
    timestamp: *const c_void,
    gpu_usage: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_double) -> AdlxResult,
    gpu_clock_speed: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_int) -> AdlxResult,
    gpu_vram_clock_speed: *const c_void,
    gpu_temperature: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_double) -> AdlxResult,
    gpu_hotspot_temperature: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_double) -> AdlxResult,
    gpu_power: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_double) -> AdlxResult,
    gpu_total_board_power: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_double) -> AdlxResult,
    gpu_fan_speed: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_int) -> AdlxResult,
    gpu_vram: unsafe extern "system" fn(*mut IAdlxGpuMetrics, *mut c_int) -> AdlxResult,
    gpu_voltage: *const c_void,
    gpu_intake_temperature: *const c_void,
}

type FnAdlxQueryFullVersion = unsafe extern "C" fn(*mut u64) -> AdlxResult;
type FnAdlxInitialize = unsafe extern "C" fn(u64, *mut *mut IAdlxSystem) -> AdlxResult;
type FnAdlxTerminate = unsafe extern "C" fn() -> AdlxResult;

#[derive(Debug, Clone, Default)]
pub struct AdlxGpuSnapshot {
    pub name: String,
    pub temp_c: Option<f32>,
    pub hotspot_c: Option<f32>,
    pub usage_pct: Option<f32>,
    pub vram_mb: Option<i32>,
    pub power_w: Option<f32>,
    pub fan_rpm: Option<i32>,
    pub clock_mhz: Option<i32>,
}

pub struct AdlxMonitor {
    dll: HMODULE,
    terminate_fn: Option<FnAdlxTerminate>,
    perf_services: *mut IAdlxPerfServices,
    gpu: *mut IAdlxGpu,
    gpu_name: String,
}

// ADLX objects are created, polled, and dropped exclusively on the monitor worker thread.
unsafe impl Send for AdlxMonitor {}

impl AdlxMonitor {
    pub fn try_init() -> Option<Self> {
        unsafe {
            let dll = LoadLibraryW(w!("amdadlx64.dll")).ok()?;
            let query_ver: FnAdlxQueryFullVersion = std::mem::transmute(
                GetProcAddress(dll, s!("ADLXQueryFullVersion"))?,
            );
            let init_fn: FnAdlxInitialize = std::mem::transmute(
                GetProcAddress(dll, s!("ADLXInitialize"))?,
            );
            let terminate_fn: Option<FnAdlxTerminate> = GetProcAddress(dll, s!("ADLXTerminate"))
                .map(|p| std::mem::transmute(p));

            let mut full_ver: u64 = 0;
            if query_ver(&mut full_ver) != ADLX_OK {
                let _ = FreeLibrary(dll);
                return None;
            }

            let mut sys: *mut IAdlxSystem = ptr::null_mut();
            if init_fn(full_ver, &mut sys) != ADLX_OK || sys.is_null() {
                let _ = FreeLibrary(dll);
                return None;
            }

            let mut gpu_list: *mut IAdlxGpuList = ptr::null_mut();
            if ((*(*sys).vtbl).get_gpus)(sys, &mut gpu_list) != ADLX_OK || gpu_list.is_null() {
                if let Some(term) = terminate_fn {
                    term();
                }
                let _ = FreeLibrary(dll);
                return None;
            }

            let count = ((*(*gpu_list).vtbl).size)(gpu_list);
            if count == 0 {
                ((*(*gpu_list).vtbl).release)(gpu_list);
                if let Some(term) = terminate_fn {
                    term();
                }
                let _ = FreeLibrary(dll);
                return None;
            }

            let mut gpu: *mut IAdlxGpu = ptr::null_mut();
            let res = ((*(*gpu_list).vtbl).at_gpu_list)(gpu_list, 0, &mut gpu);
            ((*(*gpu_list).vtbl).release)(gpu_list);
            if res != ADLX_OK || gpu.is_null() {
                if let Some(term) = terminate_fn {
                    term();
                }
                let _ = FreeLibrary(dll);
                return None;
            }

            let mut name_ptr: *const c_char = ptr::null();
            let gpu_name = if ((*(*gpu).vtbl).name)(gpu, &mut name_ptr) == ADLX_OK && !name_ptr.is_null() {
                CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
            } else {
                "AMD Radeon GPU".to_string()
            };

            let mut perf: *mut IAdlxPerfServices = ptr::null_mut();
            if ((*(*sys).vtbl).get_performance_monitoring_services)(sys, &mut perf) != ADLX_OK || perf.is_null() {
                ((*(*gpu).vtbl).release)(gpu);
                if let Some(term) = terminate_fn {
                    term();
                }
                let _ = FreeLibrary(dll);
                return None;
            }

            log::info!("AMD ADLX initialized successfully for GPU: {}", gpu_name);
            Some(Self {
                dll,
                terminate_fn,
                perf_services: perf,
                gpu,
                gpu_name,
            })
        }
    }

    pub fn gpu_name(&self) -> &str {
        &self.gpu_name
    }

    pub fn poll(&self) -> Option<AdlxGpuSnapshot> {
        unsafe {
            let mut metrics: *mut IAdlxGpuMetrics = ptr::null_mut();
            let res = ((*(*self.perf_services).vtbl).get_current_gpu_metrics)(
                self.perf_services,
                self.gpu,
                &mut metrics,
            );
            if res != ADLX_OK || metrics.is_null() {
                return None;
            }

            let vtbl = &*(*metrics).vtbl;
            let mut snap = AdlxGpuSnapshot {
                name: self.gpu_name.clone(),
                ..Default::default()
            };

            let mut val_d: c_double = 0.0;
            if (vtbl.gpu_temperature)(metrics, &mut val_d) == ADLX_OK && val_d > 0.0 && val_d < 150.0 {
                snap.temp_c = Some(val_d as f32);
            }
            if (vtbl.gpu_hotspot_temperature)(metrics, &mut val_d) == ADLX_OK && val_d > 0.0 && val_d < 150.0 {
                snap.hotspot_c = Some(val_d as f32);
            }
            if (vtbl.gpu_usage)(metrics, &mut val_d) == ADLX_OK && (0.0..=100.0).contains(&val_d) {
                snap.usage_pct = Some(val_d as f32);
            }
            if (vtbl.gpu_total_board_power)(metrics, &mut val_d) == ADLX_OK && val_d >= 0.0 {
                snap.power_w = Some(val_d as f32);
            } else if (vtbl.gpu_power)(metrics, &mut val_d) == ADLX_OK && val_d >= 0.0 {
                snap.power_w = Some(val_d as f32);
            }

            let mut val_i: c_int = 0;
            if (vtbl.gpu_vram)(metrics, &mut val_i) == ADLX_OK && val_i >= 0 {
                snap.vram_mb = Some(val_i);
            }
            if (vtbl.gpu_fan_speed)(metrics, &mut val_i) == ADLX_OK && val_i >= 0 {
                snap.fan_rpm = Some(val_i);
            }
            if (vtbl.gpu_clock_speed)(metrics, &mut val_i) == ADLX_OK && val_i >= 0 {
                snap.clock_mhz = Some(val_i);
            }

            (vtbl.release)(metrics);
            Some(snap)
        }
    }
}

impl Drop for AdlxMonitor {
    fn drop(&mut self) {
        unsafe {
            if !self.perf_services.is_null() {
                ((*(*self.perf_services).vtbl).release)(self.perf_services);
            }
            if !self.gpu.is_null() {
                ((*(*self.gpu).vtbl).release)(self.gpu);
            }
            if let Some(term) = self.terminate_fn {
                term();
            }
            let _ = FreeLibrary(self.dll);
        }
    }
}
