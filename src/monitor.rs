use crate::adlx::AdlxMonitor;
use crate::config::{AppConfig, TrafficUnitBase, TrafficUnitScale};
use crate::gpu_win::WinGpuMonitor;
use crate::pawnio::PawnIoCpu;
use parking_lot::RwLock;
use std::collections::{HashMap, VecDeque};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterValue,
    PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone)]
pub struct ProcessStat {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub mem_mb: f32,
}

#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub letter: String,
    pub free_gb: f32,
    pub total_gb: f32,
}

#[derive(Debug, Clone)]
pub struct AdapterInfo {
    pub name: String,
    pub rx_bytes_sec: u64,
    pub tx_bytes_sec: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SystemMetrics {
    pub cpu_usage: f32,
    pub mem_usage: f32,
    pub mem_used_gb: f32,
    pub mem_total_gb: f32,

    pub net_up_bytes: u64,
    pub net_down_bytes: u64,
    pub adapters: Vec<AdapterInfo>,

    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,

    pub cpu_temp_c: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_hotspot_c: Option<f32>,
    pub gpu_usage: Option<f32>,
    pub gpu_vram_mb: Option<i32>,
    pub gpu_power_w: Option<f32>,
    pub gpu_fan_rpm: Option<i32>,
    pub gpu_clock_mhz: Option<i32>,
    pub gpu_name: String,
    pub sensor_backend: String,

    pub top_cpu_procs: Vec<ProcessStat>,
    pub top_mem_procs: Vec<ProcessStat>,
    pub drives: Vec<DriveInfo>,

    // 60-second history for modern dashboard sparklines
    pub cpu_history: VecDeque<f32>,
    pub gpu_history: VecDeque<f32>,
    pub mem_history: VecDeque<f32>,
    pub net_down_history: VecDeque<f32>,
    pub net_up_history: VecDeque<f32>,
}

struct PdhWrapper {
    query: isize,
    cpu_counter: Option<isize>,
    disk_read_counter: Option<isize>,
    disk_write_counter: Option<isize>,
    thermal_counter: Option<isize>,
}

impl PdhWrapper {
    fn new() -> Option<Self> {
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
            let cpu_counter = add("\\Processor Information(_Total)\\% Processor Utility")
                .or_else(|| add("\\Processor(_Total)\\% Processor Time"));
            let disk_read_counter = add("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec");
            let disk_write_counter = add("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec");
            let thermal_counter = add("\\Thermal Zone Information(*)\\Temperature");

            let _ = PdhCollectQueryData(query);
            Some(Self {
                query,
                cpu_counter,
                disk_read_counter,
                disk_write_counter,
                thermal_counter,
            })
        }
    }

    fn collect(&self) -> (Option<f32>, u64, u64, Option<f32>) {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return (None, 0, 0, None);
            }
            let read_f64 = |c: Option<isize>| -> Option<f64> {
                let h = c?;
                let mut val = PDH_FMT_COUNTERVALUE::default();
                if PdhGetFormattedCounterValue(h, PDH_FMT_DOUBLE, None, &mut val) == 0 {
                    Some(val.Anonymous.doubleValue)
                } else {
                    None
                }
            };
            let cpu = read_f64(self.cpu_counter).map(|v| (v as f32).clamp(0.0, 100.0));
            let disk_r = read_f64(self.disk_read_counter).unwrap_or(0.0).max(0.0) as u64;
            let disk_w = read_f64(self.disk_write_counter).unwrap_or(0.0).max(0.0) as u64;
            // PDH Thermal Zone reports Kelvin (e.g. 315.0 K -> 41.85 C)
            let temp_c = read_f64(self.thermal_counter).and_then(|k| {
                let c = (k - 273.15) as f32;
                if (10.0..125.0).contains(&c) { Some(c) } else { None }
            });
            (cpu, disk_r, disk_w, temp_c)
        }
    }
}

impl Drop for PdhWrapper {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn sample_cpu_times() -> (u64, u64, u64) {
    unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            (filetime_to_u64(idle), filetime_to_u64(kernel), filetime_to_u64(user))
        } else {
            (0, 0, 0)
        }
    }
}

fn sample_memory() -> (f32, f32, f32) {
    unsafe {
        let mut ms = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut ms).is_ok() && ms.ullTotalPhys > 0 {
            let total_gb = ms.ullTotalPhys as f32 / (1024.0 * 1024.0 * 1024.0);
            let used = ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys);
            let used_gb = used as f32 / (1024.0 * 1024.0 * 1024.0);
            let pct = (used as f64 / ms.ullTotalPhys as f64 * 100.0) as f32;
            (pct.clamp(0.0, 100.0), used_gb, total_gb)
        } else {
            (0.0, 0.0, 0.0)
        }
    }
}

fn sample_network(prev: &mut HashMap<u64, (u64, u64)>, elapsed_secs: f64, selected: &str) -> (u64, u64, Vec<AdapterInfo>) {
    let mut adapters = Vec::new();
    let mut total_rx: u64 = 0;
    let mut total_tx: u64 = 0;

    unsafe {
        let mut table_ptr: *mut MIB_IF_TABLE2 = ptr::null_mut();
        if GetIfTable2(&mut table_ptr).is_err() || table_ptr.is_null() {
            return (0, 0, adapters);
        }
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);

        for row in rows {
            if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.Type == IF_TYPE_TUNNEL {
                continue;
            }
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            // Skip filter/QoS pseudo-interfaces (only hardware/virtual adapters with alias)
            let alias_len = row.Alias.iter().position(|&c| c == 0).unwrap_or(row.Alias.len());
            let alias = String::from_utf16_lossy(&row.Alias[..alias_len]);
            if alias.is_empty()
                || alias.contains("Filter")
                || alias.contains("QoS")
                || alias.contains("WFP")
                || alias.contains("Npcap")
                || alias.contains("NPCAP")
                || alias.contains("Packet Driver")
                || alias.contains("LightWeight")
            {
                continue;
            }

            let luid = row.InterfaceLuid.Value;
            let in_oct = row.InOctets;
            let out_oct = row.OutOctets;

            let (rx_rate, tx_rate) = if let Some(&(prev_in, prev_out)) = prev.get(&luid) {
                let d_in = in_oct.saturating_sub(prev_in);
                let d_out = out_oct.saturating_sub(prev_out);
                (
                    (d_in as f64 / elapsed_secs.max(0.1)) as u64,
                    (d_out as f64 / elapsed_secs.max(0.1)) as u64,
                )
            } else {
                (0, 0)
            };
            prev.insert(luid, (in_oct, out_oct));

            // Deduplicate by alias (Windows GetIfTable2 can list lower miniport + upper LWF)
            if let Some(existing) = adapters.iter_mut().find(|a: &&mut AdapterInfo| a.name == alias) {
                existing.rx_bytes_sec = existing.rx_bytes_sec.max(rx_rate);
                existing.tx_bytes_sec = existing.tx_bytes_sec.max(tx_rate);
            } else {
                adapters.push(AdapterInfo {
                    name: alias,
                    rx_bytes_sec: rx_rate,
                    tx_bytes_sec: tx_rate,
                });
            }
        }

        FreeMibTable(table_ptr as *const _);
    }

    for a in &adapters {
        if selected.is_empty() || a.name == selected {
            total_rx = total_rx.saturating_add(a.rx_bytes_sec);
            total_tx = total_tx.saturating_add(a.tx_bytes_sec);
        }
    }

    (total_tx, total_rx, adapters)
}

fn sample_top_processes(
    prev_times: &mut HashMap<u32, u64>,
    sys_delta: u64,
) -> (Vec<ProcessStat>, Vec<ProcessStat>) {
    let mut stats = Vec::new();
    let mut next_times = HashMap::new();

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return (Vec::new(), Vec::new());
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid > 4 {
                    let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);

                    if let Ok(hproc) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                        let mut pmc = PROCESS_MEMORY_COUNTERS {
                            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                            ..Default::default()
                        };
                        let mem_mb = if GetProcessMemoryInfo(hproc, &mut pmc, pmc.cb).is_ok() {
                            pmc.WorkingSetSize as f32 / (1024.0 * 1024.0)
                        } else {
                            0.0
                        };

                        let (mut ct, mut et, mut kt, mut ut) = (
                            FILETIME::default(),
                            FILETIME::default(),
                            FILETIME::default(),
                            FILETIME::default(),
                        );
                        let mut cpu_pct = 0.0f32;
                        if GetProcessTimes(hproc, &mut ct, &mut et, &mut kt, &mut ut).is_ok() {
                            let total = filetime_to_u64(kt) + filetime_to_u64(ut);
                            if let Some(&old) = prev_times.get(&pid) {
                                if sys_delta > 0 {
                                    let d = total.saturating_sub(old);
                                    cpu_pct = ((d as f64 / sys_delta as f64) * 100.0) as f32;
                                }
                            }
                            next_times.insert(pid, total);
                        }
                        let _ = CloseHandle(hproc);
                        stats.push(ProcessStat { pid, name, cpu_pct: cpu_pct.clamp(0.0, 100.0), mem_mb });
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    *prev_times = next_times;

    let mut top_cpu = stats.clone();
    top_cpu.sort_by(|a, b| b.cpu_pct.partial_cmp(&a.cpu_pct).unwrap_or(std::cmp::Ordering::Equal));
    top_cpu.truncate(6);

    let mut top_mem = stats;
    top_mem.sort_by(|a, b| b.mem_mb.partial_cmp(&a.mem_mb).unwrap_or(std::cmp::Ordering::Equal));
    top_mem.truncate(6);

    (top_cpu, top_mem)
}

fn sample_drives() -> Vec<DriveInfo> {
    let mut out = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free_total: u64 = 0;
        let ok = unsafe {
            windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total),
                Some(&mut free_total),
            )
            .is_ok()
        };
        if ok && total > 0 {
            out.push(DriveInfo {
                letter: format!("{}:", letter as char),
                free_gb: free_avail as f32 / (1024.0 * 1024.0 * 1024.0),
                total_gb: total as f32 / (1024.0 * 1024.0 * 1024.0),
            });
        }
    }
    out
}

pub struct SystemMonitor {
    pub metrics: Arc<RwLock<SystemMetrics>>,
    pub sample_processes: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SystemMonitor {
    pub fn start(config: Arc<RwLock<AppConfig>>) -> Self {
        let metrics = Arc::new(RwLock::new(SystemMetrics::default()));
        let sample_processes = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let m_clone = Arc::clone(&metrics);
        let p_clone = Arc::clone(&sample_processes);
        let s_clone = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("trays-monitor".into())
            .spawn(move || {
                let pdh = PdhWrapper::new();
                let adlx = AdlxMonitor::try_init();
                let win_gpu = if adlx.is_none() {
                    WinGpuMonitor::try_init()
                } else {
                    None
                };
                let pawnio_cpu = PawnIoCpu::try_init();
                let mut parts = Vec::new();
                if let Some(p) = &pawnio_cpu {
                    parts.push(p.backend_label().to_string());
                }
                if let Some(a) = &adlx {
                    parts.push(format!("AMD ADLX ({})", a.gpu_name()));
                } else if let Some(wg) = &win_gpu {
                    parts.push(format!("Win PDH GPU ({})", wg.gpu_name()));
                }
                if pdh.is_some() {
                    parts.push("PDH".to_string());
                }
                let backend = if parts.is_empty() {
                    "Win32 Basic".to_string()
                } else {
                    parts.join(" + ")
                };
                log::info!("Monitor worker started with backend: {}", backend);

                let mut prev_cpu = sample_cpu_times();
                let mut prev_net: HashMap<u64, (u64, u64)> = HashMap::new();
                let mut prev_procs: HashMap<u32, u64> = HashMap::new();
                let mut last_tick = Instant::now();

                // Initial network baseline
                let _ = sample_network(&mut prev_net, 1.0, "");

                while !s_clone.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(1000));
                    if s_clone.load(Ordering::Relaxed) {
                        break;
                    }

                    let now = Instant::now();
                    let elapsed = now.duration_since(last_tick).as_secs_f64().max(0.1);
                    last_tick = now;

                    let (accurate_cpu, selected_adapter) = {
                        let cfg = config.read();
                        (cfg.monitor.accurate_cpu, cfg.monitor.selected_adapter.clone())
                    };

                    // CPU via GetSystemTimes
                    let cur_cpu = sample_cpu_times();
                    let d_idle = cur_cpu.0.saturating_sub(prev_cpu.0);
                    let d_kernel = cur_cpu.1.saturating_sub(prev_cpu.1);
                    let d_user = cur_cpu.2.saturating_sub(prev_cpu.2);
                    let d_total = d_kernel.saturating_add(d_user);
                    prev_cpu = cur_cpu;
                    let basic_cpu = if d_total > 0 {
                        ((d_total.saturating_sub(d_idle)) as f64 / d_total as f64 * 100.0) as f32
                    } else {
                        0.0
                    };

                    let (pdh_cpu, disk_r, disk_w, pdh_temp) = pdh
                        .as_ref()
                        .map(|p| p.collect())
                        .unwrap_or((None, 0, 0, None));

                    let cpu_usage = if accurate_cpu {
                        pdh_cpu.unwrap_or(basic_cpu)
                    } else {
                        basic_cpu
                    };

                    let (mem_usage, mem_used_gb, mem_total_gb) = sample_memory();
                    let (net_up, net_down, adapters) = sample_network(&mut prev_net, elapsed, &selected_adapter);

                    let gpu_snap = adlx.as_ref().and_then(|a| a.poll());
                    let win_gpu_snap = if gpu_snap.is_none() {
                        win_gpu.as_ref().and_then(|w| w.poll())
                    } else {
                        None
                    };

                    let (top_cpu, top_mem, drives) = if p_clone.load(Ordering::Relaxed) {
                        let (tc, tm) = sample_top_processes(&mut prev_procs, d_total);
                        (tc, tm, sample_drives())
                    } else {
                        (Vec::new(), Vec::new(), Vec::new())
                    };

                    let mut m = m_clone.write();
                    m.cpu_usage = cpu_usage;
                    m.mem_usage = mem_usage;
                    m.mem_used_gb = mem_used_gb;
                    m.mem_total_gb = mem_total_gb;
                    m.net_up_bytes = net_up;
                    m.net_down_bytes = net_down;
                    m.adapters = adapters;
                    m.disk_read_bytes = disk_r;
                    m.disk_write_bytes = disk_w;
                    m.cpu_temp_c = pawnio_cpu.as_ref().and_then(|c| c.read_temp_c()).or(pdh_temp);
                    m.sensor_backend = backend.clone();

                    if let Some(g) = gpu_snap {
                        m.gpu_name = g.name;
                        m.gpu_temp_c = g.temp_c;
                        m.gpu_hotspot_c = g.hotspot_c;
                        m.gpu_usage = g.usage_pct;
                        m.gpu_vram_mb = g.vram_mb;
                        m.gpu_power_w = g.power_w;
                        m.gpu_fan_rpm = g.fan_rpm;
                        m.gpu_clock_mhz = g.clock_mhz;
                    } else if let Some(wg) = win_gpu_snap {
                        m.gpu_name = wg.name;
                        m.gpu_usage = wg.usage_pct;
                        m.gpu_vram_mb = wg.vram_mb;
                    }

                    if !top_cpu.is_empty() {
                        m.top_cpu_procs = top_cpu;
                        m.top_mem_procs = top_mem;
                        m.drives = drives;
                    }

                    push_hist(&mut m.cpu_history, cpu_usage);
                    let gu = m.gpu_usage.unwrap_or(0.0);
                    push_hist(&mut m.gpu_history, gu);
                    push_hist(&mut m.mem_history, mem_usage);
                    push_hist(&mut m.net_down_history, net_down as f32 / (1024.0 * 1024.0));
                    push_hist(&mut m.net_up_history, net_up as f32 / (1024.0 * 1024.0));
                }
            })
            .ok();

        Self {
            metrics,
            sample_processes,
            stop,
            handle,
        }
    }
}

impl Drop for SystemMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn push_hist(buf: &mut VecDeque<f32>, val: f32) {
    if buf.len() >= 60 {
        buf.pop_front();
    }
    buf.push_back(val);
}

pub fn format_speed(bytes_per_sec: u64, base: TrafficUnitBase, scale: TrafficUnitScale) -> String {
    let (val, unit_suffix) = match base {
        TrafficUnitBase::Byte => (bytes_per_sec as f64, ""),
        TrafficUnitBase::Bit => (bytes_per_sec as f64 * 8.0, "b"),
    };
    match scale {
        TrafficUnitScale::KB => format!("{:.1}K{}", val / 1024.0, unit_suffix),
        TrafficUnitScale::MB => format!("{:.1}M{}", val / (1024.0 * 1024.0), unit_suffix),
        TrafficUnitScale::Auto => {
            if val >= 1024.0 * 1024.0 * 1024.0 {
                format!("{:.1}G{}", val / (1024.0 * 1024.0 * 1024.0), unit_suffix)
            } else if val >= 1024.0 * 1024.0 {
                format!("{:.1}M{}", val / (1024.0 * 1024.0), unit_suffix)
            } else if val >= 1024.0 {
                format!("{:.0}K{}", val / 1024.0, unit_suffix)
            } else {
                format!("{:.0}B{}", val, unit_suffix)
            }
        }
    }
}
