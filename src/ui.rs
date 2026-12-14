use crate::config::{
    is_autostart_enabled, set_autostart, AccentMode, AppConfig, IconPosition, TaskbarStyleState,
    TrafficUnitBase, TrafficUnitScale,
};
use crate::monitor::{format_speed, SystemMetrics, SystemMonitor};
use crate::widget::{MAIN_WND_CLASS, WM_RELOAD_CONFIG};
use eframe::egui;
use egui::{Color32, CornerRadius, Margin, Pos2, RichText, Sense, Stroke, StrokeKind, Vec2};
use parking_lot::RwLock;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Dashboard,
    Taskbar,
    Monitor,
    Thresholds,
    General,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleEditMode {
    Normal,
    Maximized,
}

struct SettingsApp {
    config: Arc<RwLock<AppConfig>>,
    monitor: SystemMonitor,
    tab: NavTab,
    style_mode: StyleEditMode,
    autostart: bool,
    status_msg: Option<(String, Instant)>,
    dirty_since: Option<Instant>,
}

impl SettingsApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_chinese_fonts(&cc.egui_ctx);
        let cfg = AppConfig::load();
        apply_theme(&cc.egui_ctx, cfg.dark_ui);
        let config = Arc::new(RwLock::new(cfg));
        let monitor = SystemMonitor::start(Arc::clone(&config));
        Self {
            config,
            monitor,
            tab: NavTab::Dashboard,
            style_mode: StyleEditMode::Normal,
            autostart: is_autostart_enabled(),
            status_msg: None,
            dirty_since: None,
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty_since = Some(Instant::now());
    }

    fn flush_if_dirty(&mut self, force: bool) {
        if let Some(since) = self.dirty_since {
            if force || since.elapsed() >= Duration::from_millis(120) {
                self.dirty_since = None;
                let res = self.config.read().save();
                match res {
                    Ok(()) => {
                        notify_daemon_reload();
                        self.status_msg = Some(("已实时应用并保存".into(), Instant::now()));
                    }
                    Err(e) => {
                        self.status_msg = Some((format!("保存失败: {e}"), Instant::now()));
                    }
                }
            }
        }
    }
}

fn is_daemon_running() -> bool {
    unsafe {
        FindWindowW(MAIN_WND_CLASS, PCWSTR::null())
            .map(|h| !h.0.is_null())
            .unwrap_or(false)
    }
}

fn build_app_icon() -> egui::IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let fx = x as f32 / (size - 1) as f32;
            let fy = y as f32 / (size - 1) as f32;
            // Rounded square mask
            let dx = (fx - 0.5).abs() - 0.34;
            let dy = (fy - 0.5).abs() - 0.34;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0);
            if dist <= 0.14 {
                // Modern blue-to-cyan gradient
                let r = (37.0 + fx * 18.0) as u8;
                let g = (99.0 + fy * 86.0) as u8;
                let b = (235.0 + fx * 15.0) as u8;
                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }
    }
    // Draw a crisp white telemetry pulse line across the icon
    let wave = [
        (5, 18), (9, 18), (12, 11), (16, 23), (20, 13), (23, 18), (27, 18),
    ];
    for w in wave.windows(2) {
        let (x0, y0) = (w[0].0 as f32, w[0].1 as f32);
        let (x1, y1) = (w[1].0 as f32, w[1].1 as f32);
        let steps = 24;
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let px = (x0 + (x1 - x0) * t).round() as i32;
            let py = (y0 + (y1 - y0) * t).round() as i32;
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let nx = px + ox;
                    let ny = py + oy;
                    if nx >= 2 && nx < 30 && ny >= 2 && ny < 30 {
                        let idx = ((ny as usize) * size + (nx as usize)) * 4;
                        rgba[idx] = 255;
                        rgba[idx + 1] = 255;
                        rgba[idx + 2] = 255;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

fn notify_daemon_reload() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(MAIN_WND_CLASS, PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(hwnd, WM_RELOAD_CONFIG, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn notify_daemon_exit() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(MAIN_WND_CLASS, PCWSTR::null()) {
            if !hwnd.0.is_null() {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn install_chinese_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];
    for path in candidates {
        if let Ok(data) = std::fs::read(path) {
            fonts.font_data.insert(
                "msyh".to_owned(),
                Arc::new(egui::FontData::from_owned(data)),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "msyh".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("msyh".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if dark {
        visuals.panel_fill = Color32::from_rgb(17, 20, 27);
        visuals.window_fill = Color32::from_rgb(22, 26, 35);
        visuals.faint_bg_color = Color32::from_rgb(26, 31, 42);
        visuals.extreme_bg_color = Color32::from_rgb(13, 16, 22);
        visuals.selection.bg_fill = Color32::from_rgb(56, 130, 246);
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(31, 37, 50);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(41, 49, 66);
        visuals.widgets.active.bg_fill = Color32::from_rgb(56, 130, 246);
    }
    visuals.window_corner_radius = CornerRadius::same(10);
    ctx.set_visuals(visuals);
}

impl eframe::App for SettingsApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(1000));
        self.flush_if_dirty(false);

        let metrics = self.monitor.metrics.read().clone();

        // Left Navigation Sidebar
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(188.0)
            .frame(
                egui::Frame::NONE
                    .fill(if ctx.style().visuals.dark_mode {
                        Color32::from_rgb(14, 17, 23)
                    } else {
                        Color32::from_rgb(240, 242, 246)
                    })
                    .inner_margin(Margin::symmetric(12, 16)),
            )
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("TrayS-RS")
                            .size(22.0)
                            .strong()
                            .color(Color32::from_rgb(96, 165, 250)),
                    );
                    ui.label(
                        RichText::new("现代 Rust 任务栏与监控")
                            .size(11.5)
                            .weak(),
                    );
                    ui.add_space(18.0);

                    let nav_items = [
                        (NavTab::Dashboard, "📊  实时概览"),
                        (NavTab::Taskbar, "✨  任务栏风格"),
                        (NavTab::Monitor, "🖥  监视器外观"),
                        (NavTab::Thresholds, "🎨  配色与阈值"),
                        (NavTab::General, "⚙  设备与常规"),
                    ];
                    for (tab, label) in nav_items {
                        let selected = self.tab == tab;
                        let btn = egui::Button::new(
                            RichText::new(label).size(14.0).color(if selected {
                                Color32::WHITE
                            } else {
                                ui.visuals().text_color()
                            }),
                        )
                        .min_size(Vec2::new(164.0, 36.0))
                        .corner_radius(CornerRadius::same(8))
                        .fill(if selected {
                            Color32::from_rgb(37, 99, 235)
                        } else {
                            Color32::TRANSPARENT
                        });
                        if ui.add(btn).clicked() {
                            self.tab = tab;
                        }
                        ui.add_space(4.0);
                    }

                    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                        ui.add_space(4.0);
                        if let Some((msg, t)) = &self.status_msg {
                            if t.elapsed() < Duration::from_secs(4) {
                                ui.label(
                                    RichText::new(msg)
                                        .size(11.5)
                                        .color(Color32::from_rgb(74, 222, 128)),
                                );
                            }
                        }
                        ui.separator();
                        let gpu_label = if metrics.gpu_name.is_empty() {
                            "检测中...".to_string()
                        } else {
                            metrics.gpu_name.clone()
                        };
                        ui.label(RichText::new(gpu_label).size(11.0).weak());
                        ui.label(RichText::new("v2.0.0 · Rust Native").size(11.0).weak());
                    });
                });
            });

        // Main Content Area
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(Margin::symmetric(22, 18)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    match self.tab {
                        NavTab::Dashboard => self.render_dashboard(ui, &metrics),
                        NavTab::Taskbar => self.render_taskbar(ui),
                        NavTab::Monitor => self.render_monitor(ui),
                        NavTab::Thresholds => self.render_thresholds(ui),
                        NavTab::General => self.render_general(ui, ctx, &metrics),
                    }
                });
            });
    }
}

impl SettingsApp {
    fn render_dashboard(&self, ui: &mut egui::Ui, m: &SystemMetrics) {
        let cfg = self.config.read().clone();
        ui.label(RichText::new("实时硬件概览").size(20.0).strong());
        ui.label(
            RichText::new(format!("传感器引擎：{}", m.sensor_backend))
                .size(12.5)
                .weak(),
        );
        ui.add_space(14.0);

        ui.columns(2, |cols| {
            metric_card(
                &mut cols[0],
                "CPU 占用",
                &format!("{:.1}%", m.cpu_usage),
                &m.cpu_temp_c
                    .map(|t| format!("温度 {:.0}°C", t))
                    .unwrap_or_else(|| "PDH 实时负载监控".into()),
                Color32::from_rgb(59, 130, 246),
                &m.cpu_history,
                100.0,
            );
            cols[0].add_space(12.0);
            metric_card(
                &mut cols[0],
                "GPU 状态 (ADLX)",
                &m.gpu_temp_c
                    .map(|t| format!("{:.0}°C", t))
                    .unwrap_or_else(|| "--°C".into()),
                &format!(
                    "占用 {} · 热点 {} · 功耗 {}",
                    m.gpu_usage.map(|v| format!("{:.0}%", v)).unwrap_or_else(|| "--".into()),
                    m.gpu_hotspot_c.map(|v| format!("{:.0}°C", v)).unwrap_or_else(|| "--".into()),
                    m.gpu_power_w.map(|v| format!("{:.0}W", v)).unwrap_or_else(|| "--".into()),
                ),
                Color32::from_rgb(16, 185, 129),
                &m.gpu_history,
                100.0,
            );

            metric_card(
                &mut cols[1],
                "内存使用",
                &format!("{:.1}%", m.mem_usage),
                &format!("{:.1} GB / {:.1} GB", m.mem_used_gb, m.mem_total_gb),
                Color32::from_rgb(168, 85, 247),
                &m.mem_history,
                100.0,
            );
            cols[1].add_space(12.0);
            let dn = format_speed(m.net_down_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale);
            let up = format_speed(m.net_up_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale);
            metric_card(
                &mut cols[1],
                "实时网络流量",
                &format!("↓ {}", dn),
                &format!("↑ {} · 磁盘读 {} / 写 {}",
                    up,
                    format_speed(m.disk_read_bytes, TrafficUnitBase::Byte, TrafficUnitScale::Auto),
                    format_speed(m.disk_write_bytes, TrafficUnitBase::Byte, TrafficUnitScale::Auto),
                ),
                Color32::from_rgb(245, 158, 11),
                &m.net_down_history,
                10.0,
            );
        });

        ui.add_space(14.0);
        card_frame(ui, |ui| {
            ui.label(RichText::new("显卡详细信息 (AMD ADLX 原生直读)").size(14.5).strong());
            ui.add_space(6.0);
            egui::Grid::new("gpu_grid").num_columns(4).spacing([24.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new("显卡型号").weak());
                ui.label(if m.gpu_name.is_empty() { "未检测到 AMD 显卡" } else { &m.gpu_name });
                ui.label(RichText::new("显存已用").weak());
                ui.label(m.gpu_vram_mb.map(|v| format!("{} MB", v)).unwrap_or_else(|| "--".into()));
                ui.end_row();

                ui.label(RichText::new("核心频率").weak());
                ui.label(m.gpu_clock_mhz.map(|v| format!("{} MHz", v)).unwrap_or_else(|| "--".into()));
                ui.label(RichText::new("风扇转速").weak());
                ui.label(m.gpu_fan_rpm.map(|v| format!("{} RPM", v)).unwrap_or_else(|| "--".into()));
                ui.end_row();
            });
        });
    }

    fn render_taskbar(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("任务栏风格与图标布局").size(20.0).strong());
        ui.label(
            RichText::new("采用事件感知与 RAII 零泄漏 COM，彻底告别原版 11ms 轮询卡顿")
                .size(12.5)
                .weak(),
        );
        ui.add_space(14.0);

        let mut changed = false;
        {
            let mut cfg = self.config.write();

            card_frame(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut cfg.taskbar.enabled, RichText::new("启用任务栏透明 / 玻璃 / 亚克力效果").size(15.0).strong()).changed() {
                        changed = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.checkbox(&mut cfg.taskbar.keep_topmost, "任务栏保持置顶").changed() {
                            changed = true;
                        }
                    });
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.style_mode, StyleEditMode::Normal, "🖥 常规状态");
                    ui.selectable_value(&mut self.style_mode, StyleEditMode::Maximized, "🗖 窗口最大化时");
                });
                ui.add_space(10.0);

                let target: &mut TaskbarStyleState = match self.style_mode {
                    StyleEditMode::Normal => &mut cfg.taskbar.normal,
                    StyleEditMode::Maximized => &mut cfg.taskbar.maximized,
                };

                ui.label(RichText::new("背景材质").size(13.5).strong());
                ui.add_space(6.0);
                let btn_w = ((ui.available_width() - 24.0) / 4.0).max(100.0);
                ui.horizontal(|ui| {
                    let modes = [
                        (AccentMode::Default, "默认系统", "恢复 Windows 原生"),
                        (AccentMode::Transparent, "全透明", "纯净无遮挡"),
                        (AccentMode::Blur, "毛玻璃", "经典高斯模糊"),
                        (AccentMode::Acrylic, "亚克力", "现代半透磨砂"),
                    ];
                    for (mode, title, sub) in modes {
                        let sel = target.mode == mode;
                        let resp = ui.add(
                            egui::Button::new(
                                RichText::new(format!("{title}\n{sub}")).size(12.5).color(if sel {
                                    Color32::WHITE
                                } else {
                                    ui.visuals().text_color()
                                }),
                            )
                            .min_size(Vec2::new(btn_w, 52.0))
                            .corner_radius(CornerRadius::same(8))
                            .fill(if sel {
                                Color32::from_rgb(37, 99, 235)
                            } else {
                                ui.visuals().widgets.inactive.bg_fill
                            }),
                        );
                        if resp.clicked() {
                            target.mode = mode;
                            changed = true;
                        }
                    }
                });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label("色调与不透明度：");
                    let mut rgba = Color32::from_rgba_unmultiplied(
                        target.color[0],
                        target.color[1],
                        target.color[2],
                        target.color[3],
                    );
                    if egui::color_picker::color_edit_button_srgba(
                        ui,
                        &mut rgba,
                        egui::color_picker::Alpha::OnlyBlend,
                    )
                    .changed()
                    {
                        target.color = rgba.to_array();
                        changed = true;
                    }
                    let mut alpha = target.color[3] as u32;
                    if ui
                        .add(egui::Slider::new(&mut alpha, 0..=255).text("透明度"))
                        .changed()
                    {
                        target.color[3] = alpha as u8;
                        changed = true;
                    }
                });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("任务栏图标位置").size(15.0).strong());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    for (pos, label) in [
                        (IconPosition::Default, "⬅ 默认靠左"),
                        (IconPosition::Center, "⬌ 居中对齐"),
                        (IconPosition::Right, "➡ 靠右对齐"),
                    ] {
                        let sel = cfg.taskbar.icon_position == pos;
                        if ui
                            .add(
                                egui::Button::new(RichText::new(label).size(13.5).color(if sel {
                                    Color32::WHITE
                                } else {
                                    ui.visuals().text_color()
                                }))
                                .min_size(Vec2::new(120.0, 34.0))
                                .corner_radius(CornerRadius::same(8))
                                .fill(if sel {
                                    Color32::from_rgb(37, 99, 235)
                                } else {
                                    ui.visuals().widgets.inactive.bg_fill
                                }),
                            )
                            .clicked()
                        {
                            cfg.taskbar.icon_position = pos;
                            changed = true;
                        }
                    }
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label("状态检测周期：");
                    if ui
                        .add(egui::Slider::new(&mut cfg.taskbar.refresh_ms, 100..=1000).suffix(" ms"))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new("(推荐 150~300ms，流畅且极低占用)").size(11.5).weak());
                });
            });
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn render_monitor(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("监视器外观与模块").size(20.0).strong());
        ui.add_space(12.0);

        let mut changed = false;
        {
            let mut cfg = self.config.write();
            let m = &mut cfg.monitor;

            card_frame(ui, |ui| {
                if ui.checkbox(&mut m.enabled, RichText::new("启用系统监视器").size(15.0).strong()).changed() {
                    changed = true;
                }
                ui.add_space(8.0);
                egui::Grid::new("mon_modules").num_columns(3).spacing([20.0, 8.0]).show(ui, |ui| {
                    changed |= ui.checkbox(&mut m.show_traffic, "显示实时网速").changed();
                    changed |= ui.checkbox(&mut m.show_usage, "显示 CPU / 内存占用").changed();
                    changed |= ui.checkbox(&mut m.show_temperature, "显示 CPU / GPU 温度").changed();
                    ui.end_row();
                    changed |= ui.checkbox(&mut m.show_disk, "显示磁盘读写").changed();
                    changed |= ui.checkbox(&mut m.show_time, "显示时间日期").changed();
                    changed |= ui.checkbox(&mut m.accurate_cpu, "准确占用 (PDH)").changed();
                    ui.end_row();
                    changed |= ui.checkbox(&mut m.show_hover_info, "鼠标悬停详情浮窗").changed();
                    changed |= ui.checkbox(&mut m.swap_up_down, "下载在上传上方").changed();
                    changed |= ui.checkbox(&mut m.compact, "简约紧凑列宽").changed();
                    ui.end_row();
                });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("显示模式与位置").size(15.0).strong());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.selectable_label(!m.floating, "📌 嵌入任务栏").clicked() {
                        m.floating = false;
                        changed = true;
                    }
                    if ui.selectable_label(m.floating, "🪟 桌面悬浮胶囊 (可拖拽)").clicked() {
                        m.floating = true;
                        changed = true;
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if !m.floating {
                        changed |= ui.checkbox(&mut m.position_left, "放在任务栏左侧").changed();
                        changed |= ui.checkbox(&mut m.background_blend, "透明背景融合").changed();
                    } else {
                        changed |= ui.checkbox(&mut m.floating_vertical, "竖排显示").changed();
                        changed |= ui.checkbox(&mut m.click_through, "鼠标穿透").changed();
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("监视器字体大小：");
                    changed |= ui
                        .add(egui::Slider::new(&mut m.font_size, 10.0..=20.0).suffix(" px"))
                        .changed();
                });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("自定义标签文字").size(15.0).strong());
                ui.add_space(6.0);
                egui::Grid::new("labels_grid").num_columns(4).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("上传:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_upload).desired_width(80.0)).changed();
                    ui.label("下载:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_download).desired_width(80.0)).changed();
                    ui.end_row();
                    ui.label("CPU 占用:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_cpu_usage).desired_width(80.0)).changed();
                    ui.label("内存占用:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_mem_usage).desired_width(80.0)).changed();
                    ui.end_row();
                    ui.label("CPU 温度:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_cpu_temp).desired_width(80.0)).changed();
                    ui.label("GPU 温度:");
                    changed |= ui.add(egui::TextEdit::singleline(&mut m.label_gpu_temp).desired_width(80.0)).changed();
                    ui.end_row();
                });
            });
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn render_thresholds(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("告警阈值、单位与配色").size(20.0).strong());
        ui.add_space(12.0);

        let mut changed = false;
        {
            let mut cfg = self.config.write();

            card_frame(ui, |ui| {
                ui.label(RichText::new("网速单位").size(15.0).strong());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    changed |= ui.radio_value(&mut cfg.monitor.unit_base, TrafficUnitBase::Byte, "Byte (B/s)").changed();
                    changed |= ui.radio_value(&mut cfg.monitor.unit_base, TrafficUnitBase::Bit, "Bit (bps)").changed();
                    ui.separator();
                    changed |= ui.radio_value(&mut cfg.monitor.unit_scale, TrafficUnitScale::Auto, "智能自动").changed();
                    changed |= ui.radio_value(&mut cfg.monitor.unit_scale, TrafficUnitScale::KB, "固定 KB").changed();
                    changed |= ui.radio_value(&mut cfg.monitor.unit_scale, TrafficUnitScale::MB, "固定 MB").changed();
                });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("预警 / 警告阈值").size(15.0).strong());
                ui.add_space(8.0);
                let dark = ui.visuals().dark_mode;
                let warn_col = if dark { Color32::from_rgb(251, 191, 36) } else { Color32::from_rgb(217, 119, 6) };
                let crit_col = if dark { Color32::from_rgb(248, 113, 113) } else { Color32::from_rgb(220, 38, 38) };
                let th = &mut cfg.thresholds;
                egui::Grid::new("th_grid").num_columns(3).spacing([24.0, 8.0]).show(ui, |ui| {
                    ui.label("项目");
                    ui.label(RichText::new("预警阈值").strong().color(warn_col));
                    ui.label(RichText::new("警告阈值").strong().color(crit_col));
                    ui.end_row();

                    ui.label("网速 (MB/s)");
                    changed |= ui.add(egui::DragValue::new(&mut th.traffic_warn_mb).range(1.0..=1000.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut th.traffic_crit_mb).range(1.0..=2000.0)).changed();
                    ui.end_row();

                    ui.label("温度 (°C)");
                    changed |= ui.add(egui::DragValue::new(&mut th.temp_warn).range(30.0..=110.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut th.temp_crit).range(40.0..=120.0)).changed();
                    ui.end_row();

                    ui.label("CPU 占用 (%)");
                    changed |= ui.add(egui::DragValue::new(&mut th.cpu_warn).range(10.0..=100.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut th.cpu_crit).range(20.0..=100.0)).changed();
                    ui.end_row();

                    ui.label("内存占用 (%)");
                    changed |= ui.add(egui::DragValue::new(&mut th.mem_warn).range(10.0..=100.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut th.mem_crit).range(20.0..=100.0)).changed();
                    ui.end_row();

                    ui.label("磁盘读写 (MB/s)");
                    changed |= ui.add(egui::DragValue::new(&mut th.disk_warn_mb).range(1.0..=5000.0)).changed();
                    changed |= ui.add(egui::DragValue::new(&mut th.disk_crit_mb).range(10.0..=10000.0)).changed();
                    ui.end_row();
                });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("监视器文字与背景配色").size(15.0).strong());
                ui.add_space(10.0);
                let c = &mut cfg.colors;
                egui::Grid::new("colors_grid").num_columns(3).spacing([28.0, 10.0]).show(ui, |ui| {
                    changed |= rgb_picker(ui, "常规文字", &mut c.text_normal);
                    changed |= rgb_picker(ui, "预警文字", &mut c.text_warn);
                    changed |= rgb_picker(ui, "警告文字", &mut c.text_crit);
                    ui.end_row();

                    changed |= rgb_picker(ui, "温度正常", &mut c.temp_normal);
                    changed |= rgb_picker(ui, "温度预警", &mut c.temp_warn);
                    changed |= rgb_picker(ui, "温度警告", &mut c.temp_crit);
                    ui.end_row();

                    ui.horizontal(|ui| {
                        let mut bg = Color32::from_rgba_unmultiplied(
                            c.background[0],
                            c.background[1],
                            c.background[2],
                            c.background[3],
                        );
                        if egui::color_picker::color_edit_button_srgba(
                            ui,
                            &mut bg,
                            egui::color_picker::Alpha::OnlyBlend,
                        )
                        .changed()
                        {
                            c.background = bg.to_array();
                            changed = true;
                        }
                        ui.label("悬浮窗背景色");
                    });
                    ui.end_row();
                });
            });
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn render_general(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, m: &SystemMetrics) {
        ui.label(RichText::new("设备选择与常规设置").size(20.0).strong());
        ui.add_space(12.0);

        let mut changed = false;
        let mut theme_changed = None;
        {
            let mut cfg = self.config.write();

            card_frame(ui, |ui| {
                ui.label(RichText::new("监控网卡选择").size(15.0).strong());
                ui.add_space(6.0);
                let selected_label = if cfg.monitor.selected_adapter.is_empty() {
                    "自动汇总全部活动网卡".to_string()
                } else {
                    cfg.monitor.selected_adapter.clone()
                };
                egui::ComboBox::from_id_salt("nic_combo")
                    .selected_text(selected_label)
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_value(&mut cfg.monitor.selected_adapter, String::new(), "自动汇总全部活动网卡").changed() {
                            changed = true;
                        }
                        for a in &m.adapters {
                            if ui.selectable_value(&mut cfg.monitor.selected_adapter, a.name.clone(), &a.name).changed() {
                                changed = true;
                            }
                        }
                    });
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                ui.label(RichText::new("应用与启动").size(15.0).strong());
                ui.add_space(8.0);
                if ui.checkbox(&mut self.autostart, "开机自动静默启动 (推荐)").changed() {
                    match set_autostart(self.autostart) {
                        Ok(()) => self.status_msg = Some(("已更新开机启动项".into(), Instant::now())),
                        Err(e) => {
                            self.autostart = !self.autostart;
                            self.status_msg = Some((e, Instant::now()));
                        }
                    }
                }
                changed |= ui.checkbox(&mut cfg.show_tray_icon, "显示右下角系统托盘图标").changed();
                if ui.checkbox(&mut cfg.dark_ui, "现代深色设置界面").changed() {
                    changed = true;
                    theme_changed = Some(cfg.dark_ui);
                }
            });

            ui.add_space(12.0);
            card_frame(ui, |ui| {
                let running = is_daemon_running();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("后台守护进程：").size(15.0).strong());
                    if running {
                        ui.label(RichText::new("● 运行中 (任务栏监控已激活)").color(Color32::from_rgb(34, 197, 94)));
                    } else {
                        ui.label(RichText::new("○ 未启动").color(Color32::from_rgb(245, 158, 11)));
                        if ui.button("▶ 立即启动后台守护").clicked() {
                            if let Ok(exe) = std::env::current_exe() {
                                let _ = std::process::Command::new(exe).arg("--daemon").spawn();
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("🔄 恢复默认设置").clicked() {
                        *cfg = AppConfig::default();
                        changed = true;
                        theme_changed = Some(cfg.dark_ui);
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("⏻ 完全退出 TrayS-RS 后台").color(Color32::WHITE))
                                .fill(Color32::from_rgb(220, 38, 38)),
                        )
                        .clicked()
                    {
                        notify_daemon_exit();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("配置文件位置：{}", AppConfig::config_path().display()))
                        .size(11.5)
                        .weak(),
                );
            });
        }

        if let Some(dark) = theme_changed {
            apply_theme(ctx, dark);
        }
        if changed {
            self.mark_dirty();
        }
    }
}

fn card_frame(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let dark = ui.visuals().dark_mode;
    egui::Frame::NONE
        .fill(if dark {
            Color32::from_rgb(24, 29, 39)
        } else {
            Color32::WHITE
        })
        .stroke(Stroke::new(
            1.0_f32,
            if dark {
                Color32::from_rgb(42, 50, 66)
            } else {
                Color32::from_rgb(220, 226, 235)
            },
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        });
}

fn metric_card(
    ui: &mut egui::Ui,
    title: &str,
    big_val: &str,
    subtitle: &str,
    accent: Color32,
    history: &VecDeque<f32>,
    max_scale: f32,
) {
    card_frame(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(13.0).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(big_val).size(22.0).strong().color(accent));
            });
        });
        ui.label(RichText::new(subtitle).size(12.0).weak());
        ui.add_space(8.0);

        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 18),
        );

        if history.len() >= 2 {
            let dyn_max = history
                .iter()
                .copied()
                .fold(max_scale, f32::max)
                .max(1.0);
            let n = history.len();
            let points: Vec<Pos2> = history
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let x = rect.left() + (i as f32 / (n - 1) as f32) * rect.width();
                    let norm = (v / dyn_max).clamp(0.0, 1.0);
                    let y = rect.bottom() - 3.0 - norm * (rect.height() - 6.0);
                    Pos2::new(x, y)
                })
                .collect();
            painter.add(egui::Shape::line(points, Stroke::new(2.0_f32, accent)));
        }
        painter.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 45)),
            StrokeKind::Inside,
        );
    });
}

fn rgb_picker(ui: &mut egui::Ui, label: &str, rgb_arr: &mut [u8; 3]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mut c = Color32::from_rgb(rgb_arr[0], rgb_arr[1], rgb_arr[2]);
        if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed() {
            rgb_arr[0] = c.r();
            rgb_arr[1] = c.g();
            rgb_arr[2] = c.b();
            changed = true;
        }
        ui.label(label);
        ui.add_space(6.0);
    });
    changed
}

pub fn run_settings_window() {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("TrayS-RS 现代设置")
            .with_icon(Arc::new(build_app_icon()))
            .with_inner_size([860.0, 580.0])
            .with_min_inner_size([740.0, 500.0]),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native(
        "TrayS-RS",
        options,
        Box::new(|cc| Ok(Box::new(SettingsApp::new(cc)))),
    ) {
        log::error!("eframe::run_native failed: {}", e);
    }
}
