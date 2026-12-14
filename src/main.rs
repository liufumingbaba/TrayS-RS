#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adlx;
mod config;
mod gpu_win;
mod monitor;
mod pawnio;
mod taskbar;
mod ui;
mod widget;

use simplelog::{Config as LogConfig, LevelFilter, WriteLogger};
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

fn init_logging() {
    let mut dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    dir.push("TrayS-RS");
    let _ = fs::create_dir_all(&dir);
    let log_path = dir.join("trays.log");
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = WriteLogger::init(LevelFilter::Info, LogConfig::default(), file);
    }
    std::panic::set_hook(Box::new(|info| {
        log::error!("PANIC: {}", info);
    }));
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    init_logging();

    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--test-sensors") {
        run_sensor_self_test();
        return;
    }

    if args.iter().any(|a| a == "--settings") {
        // Prevent duplicate settings windows via a named mutex
        unsafe {
            let _m = CreateMutexW(None, false, w!("Local\\TrayS_RS_Settings_Mutex"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return;
            }
        }
        ui::run_settings_window();
        return;
    }

    let daemon_only = args.iter().any(|a| a == "--daemon");

    // Ensure only one daemon instance runs
    unsafe {
        let _mutex = CreateMutexW(None, false, w!("Local\\TrayS_RS_Daemon_Mutex"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Daemon is already running: just open the modern Settings window!
            if let Ok(h) = FindWindowW(widget::MAIN_WND_CLASS, PCWSTR::null()) {
                if !h.0.is_null() {
                    widget::spawn_settings_window();
                }
            }
            return;
        }
    }

    log::info!("Starting TrayS-RS daemon (open_settings={})", !daemon_only);
    widget::run_daemon(!daemon_only);
}

fn run_sensor_self_test() {
    use parking_lot::RwLock;
    use std::sync::Arc;
    use std::time::Duration;

    let cfg = Arc::new(RwLock::new(config::AppConfig::default()));
    let mon = monitor::SystemMonitor::start(cfg);
    std::thread::sleep(Duration::from_millis(2200));
    let m = mon.metrics.read().clone();
    println!("=== TrayS-RS Sensor Self-Test ===");
    println!("Backend    : {}", m.sensor_backend);
    println!("CPU Usage  : {:.1}%", m.cpu_usage);
    println!("CPU Temp   : {:?}", m.cpu_temp_c);
    println!("Memory     : {:.1}/{:.1} GB ({:.1}%)", m.mem_used_gb, m.mem_total_gb, m.mem_usage);
    println!("GPU Name   : {}", m.gpu_name);
    println!("GPU Temp   : {:?} C (Hotspot: {:?} C)", m.gpu_temp_c, m.gpu_hotspot_c);
    println!("GPU Usage  : {:?} %", m.gpu_usage);
    println!("GPU VRAM   : {:?} MB", m.gpu_vram_mb);
    println!("GPU Power  : {:?} W", m.gpu_power_w);
    println!("GPU Fan    : {:?} RPM", m.gpu_fan_rpm);
    println!("Net Up/Dn  : {} / {} B/s", m.net_up_bytes, m.net_down_bytes);
    println!("Disk R/W   : {} / {} B/s", m.disk_read_bytes, m.disk_write_bytes);
    println!("Adapters   : {:?}", m.adapters.iter().map(|a| &a.name).collect::<Vec<_>>());
}
