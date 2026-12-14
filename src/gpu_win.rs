//! Generic Windows GPU monitor using Win32 `EnumDisplayDevicesW` and native PDH
//! `\GPU Engine(*)\Utilization Percentage` + `\GPU Adapter Memory(*)` counters.
//! Works on Intel UHD/Iris/Arc integrated & discrete GPUs as well as any WDDM 2.0+ GPU
//! without external DLLs or kernel drivers.

use std::collections::HashMap;
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

#[derive(Debug, Clone, Default)]
pub struct WinGpuSnapshot {
    pub name: String,
    pub usage_pct: Option<f32>,
    pub vram_mb: Option<i32>,
}

pub struct WinGpuMonitor {
    gpu_name: String,
    query: isize,
    engine_counter: Option<isize>,
    ded_mem_counter: Option<isize>,
    shared_mem_counter: Option<isize>,
}

unsafe impl Send for WinGpuMonitor {}

fn is_virtual_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("oray")
        || lower.contains("todesk")
        || lower.contains("gameviewer")
        || lower.contains("virtual")
        || lower.contains("indirect")
        || lower.contains("microsoft basic")
        || lower.contains("parsec")
        || lower.contains("sunlogin")
        || lower.contains("spacedesk")
        || lower.contains("citrix")
}

fn detect_primary_gpu_name() -> String {
    let mut fallback = String::new();
    unsafe {
        let mut idx: u32 = 0;
        loop {
            let mut dd = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(PCWSTR::null(), idx, &mut dd, 0).as_bool() {
                break;
            }
            idx += 1;

            let len = dd
                .DeviceString
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(dd.DeviceString.len());
            let name = String::from_utf16_lossy(&dd.DeviceString[..len]).trim().to_string();
            if name.is_empty() {
                continue;
            }
            if !is_virtual_adapter(&name) {
                return name;
            }
            if fallback.is_empty() {
                fallback = name;
            }
        }
    }
    if fallback.is_empty() {
        "GPU".to_string()
    } else {
        fallback
    }
}

unsafe fn read_pdh_array(counter: isize) -> Vec<(String, f64)> {
    let mut buf_size: u32 = 0;
    let mut item_count: u32 = 0;
    let status = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut buf_size,
        &mut item_count,
        None,
    );
    if status != PDH_MORE_DATA && status != 0 {
        return Vec::new();
    }
    if buf_size == 0 || item_count == 0 {
        return Vec::new();
    }

    let mut raw_buf = vec![0u8; buf_size as usize];
    let items_ptr = raw_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    let status2 = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut buf_size,
        &mut item_count,
        Some(items_ptr),
    );
    if status2 != 0 {
        return Vec::new();
    }

    let items = std::slice::from_raw_parts(items_ptr, item_count as usize);
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.FmtValue.CStatus != 0 {
            continue;
        }
        let name = if !item.szName.is_null() {
            item.szName.to_string().unwrap_or_default()
        } else {
            String::new()
        };
        let val = item.FmtValue.Anonymous.doubleValue;
        if val.is_finite() && val >= 0.0 {
            out.push((name, val));
        }
    }
    out
}

impl WinGpuMonitor {
    pub fn try_init() -> Option<Self> {
        let gpu_name = detect_primary_gpu_name();
        unsafe {
            let mut query: isize = 0;
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let add = |path: &str| -> Option<isize> {
                let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                let mut counter: isize = 0;
                if PdhAddEnglishCounterW(query, PCWSTR(wide.as_ptr()), 0, &mut counter) == 0 {
                    Some(counter)
                } else {
                    None
                }
            };

            let engine_counter = add("\\GPU Engine(*)\\Utilization Percentage");
            let ded_mem_counter = add("\\GPU Adapter Memory(*)\\Dedicated Usage");
            let shared_mem_counter = add("\\GPU Adapter Memory(*)\\Shared Usage");

            if engine_counter.is_none() && ded_mem_counter.is_none() && shared_mem_counter.is_none()
            {
                let _ = PdhCloseQuery(query);
                return None;
            }

            let _ = PdhCollectQueryData(query);
            log::info!("Windows PDH GPU monitor initialized ({})", gpu_name);
            Some(Self {
                gpu_name,
                query,
                engine_counter,
                ded_mem_counter,
                shared_mem_counter,
            })
        }
    }

    pub fn gpu_name(&self) -> &str {
        &self.gpu_name
    }

    pub fn poll(&self) -> Option<WinGpuSnapshot> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }

            // Match Windows Task Manager logic: sum utilization per (luid, engtype) bucket, then take max
            let usage_pct = self.engine_counter.map(|c| {
                let mut buckets: HashMap<String, f64> = HashMap::new();
                for (inst, val) in read_pdh_array(c) {
                    let key = if let Some(pos) = inst.find("engtype_") {
                        inst[pos..].to_string()
                    } else {
                        "3D".to_string()
                    };
                    *buckets.entry(key).or_insert(0.0) += val;
                }
                let peak = buckets.values().copied().fold(0.0_f64, f64::max);
                (peak as f32).clamp(0.0, 100.0)
            });

            // Adapter memory: sum dedicated + shared for the most active physical adapter
            let mut ded_max = 0.0_f64;
            if let Some(c) = self.ded_mem_counter {
                for (_, val) in read_pdh_array(c) {
                    ded_max = ded_max.max(val);
                }
            }
            let mut shared_max = 0.0_f64;
            if let Some(c) = self.shared_mem_counter {
                for (_, val) in read_pdh_array(c) {
                    shared_max = shared_max.max(val);
                }
            }
            let total_bytes = ded_max + shared_max;
            let vram_mb = if total_bytes > 0.0 {
                Some((total_bytes / (1024.0 * 1024.0)).round() as i32)
            } else {
                None
            };

            Some(WinGpuSnapshot {
                name: self.gpu_name.clone(),
                usage_pct,
                vram_mb,
            })
        }
    }
}

impl Drop for WinGpuMonitor {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}
