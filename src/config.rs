use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use windows::core::{PCWSTR, w};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccentMode {
    Default,
    Transparent,
    Blur,
    Acrylic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconPosition {
    Default,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrafficUnitBase {
    Byte,
    Bit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrafficUnitScale {
    Auto,
    KB,
    MB,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskbarStyleState {
    pub mode: AccentMode,
    /// RGBA color [r, g, b, a]
    pub color: [u8; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskbarConfig {
    pub enabled: bool,
    pub normal: TaskbarStyleState,
    pub maximized: TaskbarStyleState,
    pub icon_position: IconPosition,
    /// Safe event-driven refresh interval in ms (clamped 100..2000ms)
    pub refresh_ms: u32,
    pub keep_topmost: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorConfig {
    pub enabled: bool,
    pub show_traffic: bool,
    pub show_disk: bool,
    pub show_usage: bool,
    pub show_temperature: bool,
    pub show_time: bool,
    pub accurate_cpu: bool,
    pub show_hover_info: bool,

    pub position_left: bool,
    pub near_icons: bool,
    pub floating: bool,
    pub floating_vertical: bool,
    pub floating_x: i32,
    pub floating_y: i32,
    pub background_blend: bool,
    pub click_through: bool,
    pub swap_up_down: bool,
    pub compact: bool,

    pub unit_base: TrafficUnitBase,
    pub unit_scale: TrafficUnitScale,
    pub font_size: f32,
    pub selected_adapter: String, // empty = All adapters
    pub selected_disk: String,    // empty = _Total

    pub label_upload: String,
    pub label_download: String,
    pub label_cpu_temp: String,
    pub label_gpu_temp: String,
    pub label_cpu_usage: String,
    pub label_mem_usage: String,
    pub label_disk_read: String,
    pub label_disk_write: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThresholdsConfig {
    /// MB/s
    pub traffic_warn_mb: f32,
    pub traffic_crit_mb: f32,
    /// °C
    pub temp_warn: f32,
    pub temp_crit: f32,
    /// %
    pub cpu_warn: f32,
    pub cpu_crit: f32,
    /// %
    pub mem_warn: f32,
    pub mem_crit: f32,
    /// MB/s
    pub disk_warn_mb: f32,
    pub disk_crit_mb: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorsConfig {
    pub background: [u8; 4],
    pub text_normal: [u8; 3],
    pub text_warn: [u8; 3],
    pub text_crit: [u8; 3],
    pub temp_normal: [u8; 3],
    pub temp_warn: [u8; 3],
    pub temp_crit: [u8; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub show_tray_icon: bool,
    pub dark_ui: bool,
    pub taskbar: TaskbarConfig,
    pub monitor: MonitorConfig,
    pub thresholds: ThresholdsConfig,
    pub colors: ColorsConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            show_tray_icon: true,
            dark_ui: true,
            taskbar: TaskbarConfig {
                enabled: true,
                normal: TaskbarStyleState {
                    mode: AccentMode::Transparent,
                    color: [17, 17, 17, 0],
                },
                maximized: TaskbarStyleState {
                    mode: AccentMode::Blur,
                    color: [0, 0, 0, 120],
                },
                icon_position: IconPosition::Center,
                refresh_ms: 200,
                keep_topmost: false,
            },
            monitor: MonitorConfig {
                enabled: true,
                show_traffic: true,
                show_disk: false,
                show_usage: true,
                show_temperature: true,
                show_time: false,
                accurate_cpu: true,
                show_hover_info: true,
                position_left: true,
                near_icons: false,
                floating: false,
                floating_vertical: false,
                floating_x: 120,
                floating_y: 120,
                background_blend: true,
                click_through: false,
                swap_up_down: false,
                compact: false,
                unit_base: TrafficUnitBase::Byte,
                unit_scale: TrafficUnitScale::MB,
                font_size: 13.0,
                selected_adapter: String::new(),
                selected_disk: String::new(),
                label_upload: "上传:".into(),
                label_download: "下载:".into(),
                label_cpu_temp: "CPU:".into(),
                label_gpu_temp: "GPU:".into(),
                label_cpu_usage: "CPU:".into(),
                label_mem_usage: "内存:".into(),
                label_disk_read: "读取:".into(),
                label_disk_write: "写入:".into(),
            },
            thresholds: ThresholdsConfig {
                traffic_warn_mb: 10.0,
                traffic_crit_mb: 64.0,
                temp_warn: 66.0,
                temp_crit: 90.0,
                cpu_warn: 80.0,
                cpu_crit: 95.0,
                mem_warn: 75.0,
                mem_crit: 90.0,
                disk_warn_mb: 50.0,
                disk_crit_mb: 200.0,
            },
            colors: ColorsConfig {
                background: [20, 22, 28, 225],
                text_normal: [192, 198, 208],
                text_warn: [255, 196, 61],
                text_crit: [255, 82, 82],
                temp_normal: [34, 211, 94],
                temp_warn: [255, 159, 10],
                temp_crit: [255, 69, 58],
            },
        }
    }
}

impl AppConfig {
    pub fn config_dir() -> PathBuf {
        let mut dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push("TrayS-RS");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub fn config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(cfg) = toml::from_str::<Self>(&content) {
                return cfg;
            }
        }
        let default_cfg = Self::default();
        let _ = default_cfg.save();
        default_cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        let tmp_path = path.with_extension("toml.tmp");
        let content = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp_path, content).map_err(|e| e.to_string())?;
        fs::rename(&tmp_path, &path).map_err(|e| e.to_string())?;
        Ok(())
    }
}

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("TrayS-RS");

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_READ, &mut hkey).is_ok() {
            let mut size: u32 = 0;
            let exists = RegQueryValueExW(hkey, RUN_VALUE, None, None, None, Some(&mut size)).is_ok();
            let _ = RegCloseKey(hkey);
            return exists;
        }
        false
    }
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_WRITE, &mut hkey)
            .ok()
            .map_err(|e| format!("打开注册表失败: {e}"))?;
        let res = if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" --daemon", exe.display());
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, RUN_VALUE, 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("写入开机启动失败: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, RUN_VALUE);
            Ok(())
        };
        let _ = RegCloseKey(hkey);
        res
    }
}
