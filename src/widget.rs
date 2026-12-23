use crate::config::{AppConfig, ColorsConfig};
use crate::monitor::{format_speed, SystemMetrics, SystemMonitor};
use crate::taskbar::TaskbarManager;
use chrono::Local;
use parking_lot::RwLock;
use std::cell::RefCell;
use std::mem::size_of;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetTextExtentPoint32W, InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor,
    SetWindowRgn, ANTIALIASED_QUALITY, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
    FW_BOLD, FW_MEDIUM, FW_SEMIBOLD, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY,
    TRANSPARENT,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowExW, GetCursorPos, GetMessageW,
    GetParent, GetWindowRect, IsWindow, IsWindowVisible, KillTimer, LoadCursorW, LoadIconW,
    LoadImageW, PostQuitMessage,
    RegisterClassExW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetParent, SetTimer, SetWindowLongW, SetWindowPos, ShowWindow,
    TrackPopupMenu, TranslateMessage, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, GWL_STYLE,
    HICON, HTCAPTION, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE,
    LR_SHARED, LWA_ALPHA, LWA_COLORKEY, MF_SEPARATOR, MF_STRING, MSG, MSGFLT_ALLOW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE,
    TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WM_USER,
    WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};

pub const MAIN_WND_CLASS: PCWSTR = w!("TraySRS_MainWnd");
const WIDGET_WND_CLASS: PCWSTR = w!("TraySRS_WidgetWnd");
const POPUP_WND_CLASS: PCWSTR = w!("TraySRS_PopupWnd");

pub const WM_TRAY_ICON: u32 = WM_USER + 10;
pub const WM_RELOAD_CONFIG: u32 = WM_USER + 8888;
const WM_MOUSELEAVE: u32 = 0x02A3;
static WM_TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

const TIMER_TASKBAR: usize = 1;
const TIMER_MONITOR_PAINT: usize = 2;
const TIMER_POPUP_HIDE: usize = 3;

#[derive(Debug, Clone)]
enum PopupAction {
    OpenNetCpl,
    OpenTaskmgr,
    OpenPerfmon,
    KillPid(u32),
    OpenDrive(String),
    OpenSettings,
    OpenCompmgmt,
    OpenPowerCpl,
    ExitApp,
}

#[derive(Debug, Clone)]
struct HitZone {
    rect: RECT,
    action: PopupAction,
}

const CMD_OPEN_SETTINGS: usize = 1001;
const CMD_TOGGLE_FLOAT: usize = 1002;
const CMD_TOGGLE_STYLE: usize = 1003;
const CMD_TASKMGR: usize = 1004;
const CMD_EXIT: usize = 1005;

struct DaemonState {
    config: Arc<RwLock<AppConfig>>,
    monitor: SystemMonitor,
    taskbar: TaskbarManager,
    main_hwnd: HWND,
    widget_hwnd: HWND,
    popup_hwnd: HWND,
    last_tray_hwnd: HWND,
    tray_added: bool,
    tracking_mouse: bool,
    popup_visible: bool,
    widget_width: i32,
    widget_height: i32,
    is_floating_now: bool,
    popup_hits: Vec<HitZone>,
}

thread_local! {
    static STATE: RefCell<Option<DaemonState>> = const { RefCell::new(None) };
}

fn rgb(c: [u8; 3]) -> COLORREF {
    COLORREF((c[0] as u32) | ((c[1] as u32) << 8) | ((c[2] as u32) << 16))
}

fn pick_level_color(val: f32, warn: f32, crit: f32, normal: [u8; 3], w_col: [u8; 3], c_col: [u8; 3]) -> COLORREF {
    if val >= crit {
        rgb(c_col)
    } else if val >= warn {
        rgb(w_col)
    } else {
        rgb(normal)
    }
}

pub fn spawn_settings_window() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg("--settings").spawn();
    }
}

unsafe fn create_widget_window(hinst: HMODULE) -> Option<HWND> {
    CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        WIDGET_WND_CLASS,
        w!("TrayS-RS Monitor"),
        WS_POPUP,
        0,
        0,
        240,
        40,
        HWND::default(),
        None,
        hinst,
        None,
    )
    .ok()
}

pub fn run_daemon(open_settings_on_start: bool) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let icon = load_app_icon(32);

        // Register hidden control window class
        let wc_main = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: MAIN_WND_CLASS,
            hIcon: icon,
            ..Default::default()
        };
        RegisterClassExW(&wc_main);

        // Register taskbar/floating monitor widget class
        let wc_widget = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(widget_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: WIDGET_WND_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc_widget);

        // Register hover info popup class
        let wc_popup = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: POPUP_WND_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc_popup);

        let main_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MAIN_WND_CLASS,
            w!("TrayS-RS"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("Failed to create main daemon window");

        let widget_hwnd = create_widget_window(hinst).expect("Failed to create widget window");

        let wm_tb = RegisterWindowMessageW(w!("TaskbarCreated"));
        WM_TASKBAR_CREATED.store(wm_tb, Ordering::Relaxed);
        if wm_tb != 0 {
            // Allow TaskbarCreated from medium-integrity explorer.exe when running elevated
            let _ = ChangeWindowMessageFilterEx(main_hwnd, wm_tb, MSGFLT_ALLOW, None);
        }

        let popup_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE,
            POPUP_WND_CLASS,
            w!("TrayS-RS Info"),
            WS_POPUP,
            0,
            0,
            340,
            310,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("Failed to create popup window");

        let _ = SetLayeredWindowAttributes(popup_hwnd, COLORREF(0), 242, LWA_ALPHA);

        let cfg = Arc::new(RwLock::new(AppConfig::load()));
        let monitor = SystemMonitor::start(Arc::clone(&cfg));
        let taskbar = TaskbarManager::new();

        STATE.with(|s| {
            *s.borrow_mut() = Some(DaemonState {
                config: cfg,
                monitor,
                taskbar,
                main_hwnd,
                widget_hwnd,
                popup_hwnd,
                last_tray_hwnd: TaskbarManager::primary_tray_hwnd().unwrap_or_default(),
                tray_added: false,
                tracking_mouse: false,
                popup_visible: false,
                widget_width: 240,
                widget_height: 40,
                is_floating_now: false,
                popup_hits: Vec::new(),
            });
        });

        apply_all_settings(true);

        if open_settings_on_start {
            spawn_settings_window();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Clean shutdown: restore Windows 10 taskbar style & icon alignment!
        STATE.with(|s| {
            if let Some(mut st) = s.borrow_mut().take() {
                let _ = KillTimer(st.main_hwnd, TIMER_TASKBAR);
                let _ = KillTimer(st.main_hwnd, TIMER_MONITOR_PAINT);
                let _ = KillTimer(st.main_hwnd, TIMER_POPUP_HIDE);
                remove_tray_icon(&mut st);
                st.taskbar.restore_all();
                let _ = DestroyWindow(st.popup_hwnd);
                let _ = DestroyWindow(st.widget_hwnd);
            }
        });

        CoUninitialize();
    }
}

unsafe fn load_app_icon(size: i32) -> HICON {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    if let Ok(h) = LoadImageW(
        hinst,
        PCWSTR(1 as *const u16),
        IMAGE_ICON,
        size,
        size,
        LR_SHARED | LR_DEFAULTSIZE,
    ) {
        if !h.0.is_null() {
            return HICON(h.0);
        }
    }
    LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
}

unsafe fn add_or_update_tray_icon(st: &mut DaemonState, show: bool) {
    if show && !st.tray_added {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: st.main_hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: load_app_icon(16),
            ..Default::default()
        };
        let tip: Vec<u16> = "TrayS-RS 现代任务栏与硬件监视器".encode_utf16().collect();
        let len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..len].copy_from_slice(&tip[..len]);
        if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
            st.tray_added = true;
        }
    } else if !show && st.tray_added {
        remove_tray_icon(st);
    }
}

unsafe fn remove_tray_icon(st: &mut DaemonState) {
    if st.tray_added {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: st.main_hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        st.tray_added = false;
    }
}

unsafe fn apply_all_settings(force_taskbar: bool) {
    let snapshot = STATE.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return None };
        let st = guard.as_mut()?;
        let cfg = st.config.read().clone();
        add_or_update_tray_icon(st, cfg.show_tray_icon);
        let refresh_ms = cfg.taskbar.refresh_ms.clamp(100, 2000);
        SetTimer(st.main_hwnd, TIMER_TASKBAR, refresh_ms, None);
        SetTimer(st.main_hwnd, TIMER_MONITOR_PAINT, 1000, None);
        Some((st.widget_hwnd, cfg, st.is_floating_now))
    });
    let Some((widget_hwnd, cfg, was_floating)) = snapshot else { return };

    // Perform all Win32 window-mutation calls WITHOUT holding any RefCell borrow!
    let (new_w, new_h, now_floating) = configure_widget_window_unlocked(widget_hwnd, &cfg, was_floating);

    STATE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.widget_width = new_w;
                st.widget_height = new_h;
                st.is_floating_now = now_floating;
                st.taskbar.tick(&cfg, new_w, force_taskbar);
            }
        }
    });
    let _ = InvalidateRect(widget_hwnd, None, false);
}

unsafe fn compute_widget_size(widget_hwnd: HWND, cfg: &AppConfig) -> (i32, i32) {
    let dpi = GetDpiForWindow(widget_hwnd).max(96) as f32 / 96.0;
    let mut cols = 0;
    if cfg.monitor.show_traffic { cols += 1; }
    if cfg.monitor.show_usage { cols += 1; }
    if cfg.monitor.show_temperature { cols += 1; }
    if cfg.monitor.show_disk { cols += 1; }
    if cfg.monitor.show_time { cols += 1; }
    if cols == 0 { cols = 1; }

    let col_w = ((if cfg.monitor.compact { 78.0 } else { 92.0 }) * dpi) as i32;
    let col_gap = (14.0 * dpi) as i32;
    let pad = (14.0 * dpi) as i32;

    if cfg.monitor.floating && cfg.monitor.floating_vertical {
        let w = (124.0 * dpi) as i32;
        let h = cols * ((38.0 * dpi) as i32) + pad;
        (w, h)
    } else if cfg.monitor.floating {
        let w = cols * col_w + (cols - 1).max(0) * col_gap + pad * 2;
        let h = (44.0 * dpi) as i32;
        (w, h)
    } else {
        let mut tray_h = (40.0 * dpi) as i32;
        if let Some(tray) = TaskbarManager::primary_tray_hwnd() {
            let mut rc = RECT::default();
            if GetWindowRect(tray, &mut rc).is_ok() {
                tray_h = (rc.bottom - rc.top).max(32);
            }
        }
        (cols * col_w + (cols - 1).max(0) * col_gap + pad * 2, tray_h)
    }
}

unsafe fn compute_embedded_widget_rect(tray: HWND, w: i32, cfg: &AppConfig) -> (i32, i32, i32, i32) {
    let mut tray_rc = RECT::default();
    let _ = GetWindowRect(tray, &mut tray_rc);
    let tray_w = tray_rc.right - tray_rc.left;
    let tray_h = (tray_rc.bottom - tray_rc.top).max(32);

    let x = if cfg.monitor.position_left {
        let mut left_x = 4;
        if let Ok(rebar) = FindWindowExW(tray, HWND::default(), w!("ReBarWindow32"), PCWSTR::null()) {
            let mut rrc = RECT::default();
            if GetWindowRect(rebar, &mut rrc).is_ok() {
                let rx = rrc.left - tray_rc.left;
                if rx > 4 {
                    left_x = rx;
                }
            }
        }
        if left_x <= 4 {
            // Fallback during Explorer startup if ReBarWindow32 hasn't finished laying out yet:
            // stay strictly to the right of Start / Search controls so we never overlap them.
            for cls in [w!("Start"), w!("TrayDummySearchControl")] {
                if let Ok(child) = FindWindowExW(tray, HWND::default(), cls, PCWSTR::null()) {
                    let mut crc = RECT::default();
                    if GetWindowRect(child, &mut crc).is_ok() {
                        left_x = left_x.max(crc.right - tray_rc.left);
                    }
                }
            }
        }
        left_x
    } else {
        let mut right_x = (tray_w - w - 8).max(0);
        if let Ok(notify) = FindWindowExW(tray, HWND::default(), w!("TrayNotifyWnd"), PCWSTR::null()) {
            let mut nrc = RECT::default();
            if GetWindowRect(notify, &mut nrc).is_ok() {
                right_x = (nrc.left - tray_rc.left - w - 6).max(0);
            }
        }
        right_x
    };

    (x, 0, w, tray_h)
}

unsafe fn configure_widget_window_unlocked(widget_hwnd: HWND, cfg: &AppConfig, was_floating: bool) -> (i32, i32, bool) {
    let (w, h) = compute_widget_size(widget_hwnd, cfg);
    if !cfg.monitor.enabled {
        let _ = ShowWindow(widget_hwnd, SW_HIDE);
        return (w, h, was_floating);
    }

    if cfg.monitor.floating {
        if !was_floating {
            let _ = SetParent(widget_hwnd, HWND::default());
        }
        let mut ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE;
        if cfg.monitor.click_through {
            ex |= WS_EX_TRANSPARENT;
        }
        SetWindowLongW(widget_hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as i32);
        SetWindowLongW(widget_hwnd, GWL_EXSTYLE, ex.0 as i32);
        let alpha = cfg.colors.background[3].max(160);
        let _ = SetLayeredWindowAttributes(widget_hwnd, COLORREF(0), alpha, LWA_ALPHA);
        let _ = SetWindowPos(
            widget_hwnd,
            HWND_TOPMOST,
            cfg.monitor.floating_x,
            cfg.monitor.floating_y,
            w,
            h,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, 14, 14);
        let _ = SetWindowRgn(widget_hwnd, rgn, true);
        let _ = ShowWindow(widget_hwnd, SW_SHOWNOACTIVATE);
        (w, h, true)
    } else {
        if let Some(tray) = TaskbarManager::primary_tray_hwnd() {
            // MSDN: Clear WS_POPUP / WS_EX_TOPMOST and set WS_CHILD BEFORE calling SetParent
            SetWindowLongW(
                widget_hwnd,
                GWL_STYLE,
                (WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS).0 as i32,
            );
            let mut ex = WS_EX_TOOLWINDOW | WS_EX_LAYERED;
            if cfg.monitor.click_through {
                ex |= WS_EX_TRANSPARENT;
            }
            SetWindowLongW(widget_hwnd, GWL_EXSTYLE, ex.0 as i32);
            let _ = SetParent(widget_hwnd, tray);

            if cfg.monitor.background_blend {
                // Chroma-key dark-neutral RGB(12, 14, 18) with ANTIALIASED_QUALITY so text blends cleanly without ClearType color fringes
                let _ = SetLayeredWindowAttributes(widget_hwnd, rgb([12, 14, 18]), 255, LWA_COLORKEY);
            } else {
                let _ = SetLayeredWindowAttributes(widget_hwnd, COLORREF(0), 235, LWA_ALPHA);
            }

            let (x, y, w, h) = compute_embedded_widget_rect(tray, w, cfg);

            let _ = SetWindowRgn(widget_hwnd, None, true);
            let _ = SetWindowPos(
                widget_hwnd,
                HWND::default(),
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(widget_hwnd, SW_SHOWNOACTIVATE);
            return (w, h, false);
        }
        (w, h, was_floating)
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, w!("打开现代设置 (TrayS-RS)"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_FLOAT, w!("切换 浮动 / 任务栏嵌入"));
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE_STYLE, w!("开关 任务栏透明/玻璃风格"));
    let _ = AppendMenuW(menu, MF_STRING, CMD_TASKMGR, w!("打开任务管理器"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("退出 TrayS-RS"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

unsafe fn recover_after_explorer_restart() {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let cur_tray = TaskbarManager::primary_tray_hwnd().unwrap_or_default();
    let need_recreate = STATE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|st| !IsWindow(st.widget_hwnd).as_bool()))
            .unwrap_or(false)
    });
    let recreated = if need_recreate {
        create_widget_window(hinst)
    } else {
        None
    };

    STATE.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                if let Some(new_w) = recreated {
                    st.widget_hwnd = new_w;
                    st.is_floating_now = false;
                    st.tracking_mouse = false;
                }
                st.last_tray_hwnd = cur_tray;
                // Re-register tray icon & clear stale taskbar caches after Explorer shell restart
                st.tray_added = false;
                st.taskbar.clear_caches();
            }
        }
    });

    apply_all_settings(true);
}

unsafe extern "system" fn main_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let wm_tb = WM_TASKBAR_CREATED.load(Ordering::Relaxed);
    if wm_tb != 0 && msg == wm_tb {
        recover_after_explorer_restart();
        return LRESULT(0);
    }

    match msg {
        WM_TIMER => {
            if wparam.0 == TIMER_TASKBAR {
                let mut need_recover = false;
                let mut reposition: Option<(HWND, i32, i32, i32, i32)> = None;
                STATE.with(|cell| {
                    if let Ok(mut guard) = cell.try_borrow_mut() {
                        if let Some(st) = guard.as_mut() {
                            let cur_tray = TaskbarManager::primary_tray_hwnd().unwrap_or_default();
                            if cur_tray.0.is_null() {
                                st.last_tray_hwnd = HWND::default();
                                st.tray_added = false;
                                return;
                            }
                            let cfg = st.config.read().clone();
                            let widget_dead = !IsWindow(st.widget_hwnd).as_bool();
                            let wrong_parent = cfg.monitor.enabled
                                && !cfg.monitor.floating
                                && !widget_dead
                                && GetParent(st.widget_hwnd).unwrap_or_default() != cur_tray;
                            if widget_dead || cur_tray != st.last_tray_hwnd || wrong_parent {
                                need_recover = true;
                            } else {
                                // Retry adding tray icon if Explorer's notification area wasn't ready on the first tick
                                if cfg.show_tray_icon && !st.tray_added {
                                    add_or_update_tray_icon(st, true);
                                }
                                // Continuously align embedded widget with live ReBarWindow32 / TrayNotifyWnd
                                // so it never stays stuck at x=4 over Start/Search after Explorer restarts
                                if cfg.monitor.enabled && !cfg.monitor.floating {
                                    let (tx, ty, tw, th) =
                                        compute_embedded_widget_rect(cur_tray, st.widget_width, &cfg);
                                    let mut tray_rc = RECT::default();
                                    let mut wrc = RECT::default();
                                    let need_move = if GetWindowRect(cur_tray, &mut tray_rc).is_ok()
                                        && GetWindowRect(st.widget_hwnd, &mut wrc).is_ok()
                                    {
                                        (wrc.left - tray_rc.left) != tx
                                            || (wrc.top - tray_rc.top) != ty
                                            || (wrc.right - wrc.left) != tw
                                            || (wrc.bottom - wrc.top) != th
                                            || !IsWindowVisible(st.widget_hwnd).as_bool()
                                    } else {
                                        true
                                    };
                                    if need_move {
                                        st.widget_height = th;
                                        reposition = Some((st.widget_hwnd, tx, ty, tw, th));
                                    }
                                }
                                st.taskbar.tick(&cfg, st.widget_width, false);
                            }
                        }
                    }
                });
                if need_recover {
                    recover_after_explorer_restart();
                } else if let Some((wh, x, y, w, h)) = reposition {
                    let _ = SetWindowPos(
                        wh,
                        HWND::default(),
                        x,
                        y,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = ShowWindow(wh, SW_SHOWNOACTIVATE);
                    let _ = InvalidateRect(wh, None, false);
                }
            } else if wparam.0 == TIMER_MONITOR_PAINT {
                let hwnds = STATE.with(|cell| {
                    cell.try_borrow().ok().and_then(|g| {
                        g.as_ref().map(|st| (st.widget_hwnd, if st.popup_visible { Some(st.popup_hwnd) } else { None }))
                    })
                });
                if let Some((w_hwnd, p_opt)) = hwnds {
                    let _ = InvalidateRect(w_hwnd, None, false);
                    if let Some(p_hwnd) = p_opt {
                        let _ = InvalidateRect(p_hwnd, None, false);
                    }
                }
            } else if wparam.0 == TIMER_POPUP_HIDE {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let should_hide = STATE.with(|cell| {
                    let Ok(mut guard) = cell.try_borrow_mut() else { return None };
                    let st = guard.as_mut()?;
                    if !st.popup_visible {
                        let _ = KillTimer(st.main_hwnd, TIMER_POPUP_HIDE);
                        return None;
                    }
                    let mut wrc = RECT::default();
                    let mut prc = RECT::default();
                    let _ = GetWindowRect(st.widget_hwnd, &mut wrc);
                    let _ = GetWindowRect(st.popup_hwnd, &mut prc);
                    let in_w = pt.x >= wrc.left - 8 && pt.x <= wrc.right + 8 && pt.y >= wrc.top - 12 && pt.y <= wrc.bottom + 8;
                    let in_p = pt.x >= prc.left - 8 && pt.x <= prc.right + 8 && pt.y >= prc.top - 8 && pt.y <= prc.bottom + 12;
                    if !in_w && !in_p {
                        st.popup_visible = false;
                        st.monitor.sample_processes.store(false, Ordering::Relaxed);
                        let _ = KillTimer(st.main_hwnd, TIMER_POPUP_HIDE);
                        return Some(st.popup_hwnd);
                    }
                    None
                });
                if let Some(p_hwnd) = should_hide {
                    let _ = ShowWindow(p_hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        WM_RELOAD_CONFIG => {
            STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    let fresh = AppConfig::load();
                    *st.config.write() = fresh;
                }
            });
            apply_all_settings(true);
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONDBLCLK {
                spawn_settings_window();
            } else if ev == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                CMD_OPEN_SETTINGS => spawn_settings_window(),
                CMD_TOGGLE_FLOAT => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow().as_ref() {
                            let mut cfg = st.config.write();
                            cfg.monitor.floating = !cfg.monitor.floating;
                            let _ = cfg.save();
                        }
                    });
                    apply_all_settings(true);
                }
                CMD_TOGGLE_STYLE => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow().as_ref() {
                            let mut cfg = st.config.write();
                            cfg.taskbar.enabled = !cfg.taskbar.enabled;
                            let _ = cfg.save();
                        }
                    });
                    apply_all_settings(true);
                }
                CMD_TASKMGR => {
                    let _ = Command::new("taskmgr.exe").spawn();
                }
                CMD_EXIT => {
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn widget_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDBLCLK => {
            spawn_settings_window();
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let main_hwnd = STATE.with(|cell| {
                cell.try_borrow().ok().and_then(|g| g.as_ref().map(|st| st.main_hwnd))
            });
            if let Some(mh) = main_hwnd {
                show_context_menu(mh);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let floating = STATE.with(|cell| {
                cell.borrow().as_ref().map(|st| st.is_floating_now).unwrap_or(false)
            });
            if floating {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow().as_ref() {
                            let mut cfg = st.config.write();
                            cfg.monitor.floating_x = rc.left;
                            cfg.monitor.floating_y = rc.top;
                            let _ = cfg.save();
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let show_popup_hwnd = STATE.with(|cell| {
                let Ok(mut guard) = cell.try_borrow_mut() else { return None };
                let st = guard.as_mut()?;
                if !st.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    st.tracking_mouse = true;
                }
                let show_hover = st.config.read().monitor.show_hover_info;
                if show_hover && !st.popup_visible {
                    st.popup_visible = true;
                    st.monitor.sample_processes.store(true, Ordering::Relaxed);
                    return Some(st.popup_hwnd);
                }
                None
            });
            if let Some(popup_hwnd) = show_popup_hwnd {
                let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                let popup_w = (360.0 * dpi).round() as i32;
                let popup_h = (520.0 * dpi).round() as i32;
                let px = rc.left.max(8);
                let py = if rc.top > popup_h + 12 {
                    rc.top - popup_h - 6
                } else {
                    rc.bottom + 6
                };
                let _ = SetWindowPos(
                    popup_hwnd,
                    HWND_TOPMOST,
                    px,
                    py,
                    popup_w,
                    popup_h,
                    SWP_NOACTIVATE,
                );
                let rgn = CreateRoundRectRgn(0, 0, popup_w + 1, popup_h + 1, (14.0 * dpi) as i32, (14.0 * dpi) as i32);
                let _ = SetWindowRgn(popup_hwnd, rgn, true);
                let _ = ShowWindow(popup_hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(popup_hwnd, None, false);
                STATE.with(|cell| {
                    if let Ok(g) = cell.try_borrow() {
                        if let Some(st) = g.as_ref() {
                            SetTimer(st.main_hwnd, TIMER_POPUP_HIDE, 240, None);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            STATE.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.tracking_mouse = false;
                        if st.popup_visible {
                            SetTimer(st.main_hwnd, TIMER_POPUP_HIDE, 240, None);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let paint_data = STATE.with(|cell| {
                cell.try_borrow().ok().and_then(|g| {
                    g.as_ref().map(|st| {
                        (
                            st.config.read().clone(),
                            st.monitor.metrics.read().clone(),
                            st.widget_width,
                            st.widget_height,
                        )
                    })
                })
            });
            let mut resize_to: Option<(i32, i32)> = None;
            if let Some((cfg, metrics, w, h)) = paint_data {
                if let Some(new_w) = paint_widget(hwnd, hdc, &cfg, &metrics, w, h) {
                    resize_to = Some((new_w, h));
                }
            }
            let _ = EndPaint(hwnd, &ps);
            if let Some((new_w, h)) = resize_to {
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    0,
                    0,
                    new_w,
                    h,
                    windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_widget(
    hwnd: HWND,
    hdc: windows::Win32::Graphics::Gdi::HDC,
    cfg: &AppConfig,
    m: &SystemMetrics,
    w: i32,
    h: i32,
) -> Option<i32> {
    let mem_dc = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp);

    let full_rc = RECT { left: 0, top: 0, right: w, bottom: h };

    if cfg.monitor.floating {
        let bg_brush = CreateSolidBrush(rgb([
            cfg.colors.background[0],
            cfg.colors.background[1],
            cfg.colors.background[2],
        ]));
        let border_pen = CreatePen(PS_SOLID, 1, rgb([70, 78, 96]));
        let old_b = SelectObject(mem_dc, bg_brush);
        let old_p = SelectObject(mem_dc, border_pen);
        let _ = RoundRect(mem_dc, 0, 0, w, h, 12, 12);
        SelectObject(mem_dc, old_b);
        SelectObject(mem_dc, old_p);
        let _ = DeleteObject(bg_brush);
        let _ = DeleteObject(border_pen);
    } else {
        let key_col = if cfg.monitor.background_blend {
            rgb([12, 14, 18])
        } else {
            rgb([
                cfg.colors.background[0],
                cfg.colors.background[1],
                cfg.colors.background[2],
            ])
        };
        let brush = CreateSolidBrush(key_col);
        FillRect(mem_dc, &full_rc, brush);
        let _ = DeleteObject(brush);
    }

    let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let font_h = -(cfg.monitor.font_size * dpi).round() as i32;
    let quality = if !cfg.monitor.floating && cfg.monitor.background_blend {
        ANTIALIASED_QUALITY.0 as u32
    } else {
        CLEARTYPE_QUALITY.0 as u32
    };
    let font = CreateFontW(
        font_h,
        0,
        0,
        0,
        FW_SEMIBOLD.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        quality,
        DEFAULT_PITCH.0 as u32,
        w!("Microsoft YaHei UI"),
    );
    let old_font = SelectObject(mem_dc, font);
    SetBkMode(mem_dc, TRANSPARENT);

    // (top_label, top_val, top_color, bot_label, bot_val, bot_color, inner_gap_px)
    let mut pairs: Vec<(String, String, COLORREF, String, String, COLORREF, f32)> = Vec::new();
    let cols: &ColorsConfig = &cfg.colors;
    let th = &cfg.thresholds;

    if cfg.monitor.show_traffic {
        let up_str = format_speed(m.net_up_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale);
        let dn_str = format_speed(m.net_down_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale);
        let up_mb = m.net_up_bytes as f32 / (1024.0 * 1024.0);
        let dn_mb = m.net_down_bytes as f32 / (1024.0 * 1024.0);
        let c_up = pick_level_color(up_mb, th.traffic_warn_mb, th.traffic_crit_mb, cols.text_normal, cols.text_warn, cols.text_crit);
        let c_dn = pick_level_color(dn_mb, th.traffic_warn_mb, th.traffic_crit_mb, cols.text_normal, cols.text_warn, cols.text_crit);
        if cfg.monitor.swap_up_down {
            pairs.push((cfg.monitor.label_download.clone(), dn_str, c_dn, cfg.monitor.label_upload.clone(), up_str, c_up, 4.0));
        } else {
            pairs.push((cfg.monitor.label_upload.clone(), up_str, c_up, cfg.monitor.label_download.clone(), dn_str, c_dn, 4.0));
        }
    }

    if cfg.monitor.show_usage {
        let c_cpu = pick_level_color(m.cpu_usage, th.cpu_warn, th.cpu_crit, cols.temp_normal, cols.text_warn, cols.text_crit);
        let c_mem = pick_level_color(m.mem_usage, th.mem_warn, th.mem_crit, cols.temp_normal, cols.text_warn, cols.text_crit);
        pairs.push((
            cfg.monitor.label_cpu_usage.clone(),
            format!("{:02.0}%", m.cpu_usage),
            c_cpu,
            cfg.monitor.label_mem_usage.clone(),
            format!("{:02.0}%", m.mem_usage),
            c_mem,
            1.0,
        ));
    }

    if cfg.monitor.show_temperature {
        if let Some(cpu_t) = m.cpu_temp_c {
            let cc = pick_level_color(cpu_t, th.temp_warn, th.temp_crit, cols.temp_normal, cols.temp_warn, cols.temp_crit);
            let (gv, gc) = match (m.gpu_temp_c, m.gpu_usage) {
                (Some(t), _) => (
                    format!("{:.0}℃", t),
                    pick_level_color(t, th.temp_warn, th.temp_crit, cols.temp_normal, cols.temp_warn, cols.temp_crit),
                ),
                (None, Some(u)) => (
                    format!("{:02.0}%", u),
                    pick_level_color(u, th.cpu_warn, th.cpu_crit, cols.temp_normal, cols.text_warn, cols.text_crit),
                ),
                (None, None) => ("--℃".into(), rgb(cols.temp_normal)),
            };
            pairs.push((cfg.monitor.label_cpu_temp.clone(), format!("{:.0}℃", cpu_t), cc, cfg.monitor.label_gpu_temp.clone(), gv, gc, 1.0));
        } else {
            let (gv, gc) = match m.gpu_temp_c {
                Some(t) => (
                    format!("{:.0}℃", t),
                    pick_level_color(t, th.temp_warn, th.temp_crit, cols.temp_normal, cols.temp_warn, cols.temp_crit),
                ),
                None => ("--℃".into(), rgb(cols.temp_normal)),
            };
            let (hl, hv, hc) = if let Some(ht) = m.gpu_hotspot_c {
                (
                    "热点:".into(),
                    format!("{:.0}℃", ht),
                    pick_level_color(ht, th.temp_warn + 10.0, th.temp_crit + 10.0, cols.temp_normal, cols.temp_warn, cols.temp_crit),
                )
            } else {
                ("显占:".into(), format!("{:.0}%", m.gpu_usage.unwrap_or(0.0)), rgb(cols.temp_normal))
            };
            pairs.push((cfg.monitor.label_gpu_temp.clone(), gv, gc, hl, hv, hc, 1.0));
        }
    }

    if cfg.monitor.show_disk {
        let r_mb = m.disk_read_bytes as f32 / (1024.0 * 1024.0);
        let w_mb = m.disk_write_bytes as f32 / (1024.0 * 1024.0);
        let cr = pick_level_color(r_mb, th.disk_warn_mb, th.disk_crit_mb, cols.text_normal, cols.text_warn, cols.text_crit);
        let cw = pick_level_color(w_mb, th.disk_warn_mb, th.disk_crit_mb, cols.text_normal, cols.text_warn, cols.text_crit);
        pairs.push((
            cfg.monitor.label_disk_read.clone(),
            format_speed(m.disk_read_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale),
            cr,
            cfg.monitor.label_disk_write.clone(),
            format_speed(m.disk_write_bytes, cfg.monitor.unit_base, cfg.monitor.unit_scale),
            cw,
            3.0,
        ));
    }

    if cfg.monitor.show_time {
        let now = Local::now();
        pairs.push((
            now.format("%H:%M:%S").to_string(),
            String::new(),
            rgb(cols.text_normal),
            now.format("%m/%d %a").to_string(),
            String::new(),
            rgb([160, 174, 192]),
            0.0,
        ));
    }

    let measure_w = |s: &str| -> i32 {
        if s.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut sz = windows::Win32::Foundation::SIZE::default();
        let _ = GetTextExtentPoint32W(mem_dc, &wide, &mut sz);
        sz.cx
    };

    let pad_x = (6.0 * dpi) as i32;
    let col_gap = (8.0 * dpi) as i32;
    let vertical = cfg.monitor.floating && cfg.monitor.floating_vertical;

    let draw_pair_line = |lbl: &str, val: &str, x_left: i32, col_w: i32, y_top: i32, y_bot: i32, col: COLORREF| {
        let mut r_l = RECT { left: x_left, top: y_top, right: x_left + col_w, bottom: y_bot };
        draw_utf8_flags(mem_dc, lbl, &mut r_l, col, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP);
        if !val.is_empty() {
            let mut r_r = RECT { left: x_left, top: y_top, right: x_left + col_w, bottom: y_bot };
            draw_utf8_flags(mem_dc, val, &mut r_r, col, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP);
        }
    };

    let mut resize_target: Option<i32> = None;
    if vertical {
        let row_h = (h - pad_x) / (pairs.len().max(1) as i32);
        for (i, (tl, tv, tc, bl, bv, bc, _)) in pairs.iter().enumerate() {
            let y0 = pad_x / 2 + (i as i32) * row_h;
            draw_pair_line(tl, tv, pad_x, w - pad_x * 2, y0, y0 + row_h / 2, *tc);
            draw_pair_line(bl, bv, pad_x, w - pad_x * 2, y0 + row_h / 2, y0 + row_h, *bc);
        }
    } else {
        // Measure each column dynamically from its actual label + value width (auto-expands for 3-digit numbers!)
        let mut col_widths: Vec<i32> = Vec::with_capacity(pairs.len());
        let mut total_needed = pad_x * 2;
        for (i, (tl, tv, _, bl, bv, _, gap_f)) in pairs.iter().enumerate() {
            let lw = measure_w(tl).max(measure_w(bl));
            let vw = measure_w(tv).max(measure_w(bv));
            let igap = (*gap_f * dpi).round() as i32;
            let cw = lw + igap + vw;
            col_widths.push(cw);
            total_needed += cw;
            if i + 1 < pairs.len() {
                total_needed += col_gap;
            }
        }

        let mid_y = h / 2;
        let mut x = pad_x;
        for (i, (tl, tv, tc, bl, bv, bc, _)) in pairs.iter().enumerate() {
            let cw = col_widths[i];
            draw_pair_line(tl, tv, x, cw, 2, mid_y, *tc);
            draw_pair_line(bl, bv, x, cw, mid_y, h - 2, *bc);
            x += cw + col_gap;
        }

        // Smoothly auto-resize widget width AFTER EndPaint if content grows/shrinks
        let target_w = total_needed.max((48.0 * dpi) as i32);
        if (target_w - w).abs() >= 2 {
            let need_resize = STATE.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.widget_width = target_w;
                        return true;
                    }
                }
                false
            });
            if need_resize {
                resize_target = Some(target_w);
            }
        }
    }

    SelectObject(mem_dc, old_font);
    let _ = DeleteObject(font);
    let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem_dc);
    resize_target
}

unsafe extern "system" fn popup_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = STATE.with(|cell| {
                cell.try_borrow().ok().and_then(|g| {
                    g.as_ref().and_then(|st| {
                        // Reverse order so small buttons (e.g. Kill X) take precedence over full-row hits
                        st.popup_hits.iter().rev().find_map(|hz| {
                            if x >= hz.rect.left && x <= hz.rect.right && y >= hz.rect.top && y <= hz.rect.bottom {
                                Some(hz.action.clone())
                            } else {
                                None
                            }
                        })
                    })
                })
            });
            if let Some(act) = action {
                match act {
                    PopupAction::OpenNetCpl => { let _ = Command::new("control.exe").arg("ncpa.cpl").spawn(); }
                    PopupAction::OpenTaskmgr => { let _ = Command::new("taskmgr.exe").spawn(); }
                    PopupAction::OpenPerfmon => { let _ = Command::new("perfmon.exe").arg("/res").spawn(); }
                    PopupAction::KillPid(pid) => {
                        let _ = Command::new("taskkill.exe").args(["/F", "/PID", &pid.to_string()]).spawn();
                    }
                    PopupAction::OpenDrive(d) => { let _ = Command::new("explorer.exe").arg(format!("{d}\\")).spawn(); }
                    PopupAction::OpenSettings => spawn_settings_window(),
                    PopupAction::OpenCompmgmt => { let _ = Command::new("mmc.exe").arg("compmgmt.msc").spawn(); }
                    PopupAction::OpenPowerCpl => { let _ = Command::new("control.exe").arg("powercfg.cpl").spawn(); }
                    PopupAction::ExitApp => PostQuitMessage(0),
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let metrics = STATE.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|g| g.as_ref().map(|st| st.monitor.metrics.read().clone()))
            });
            if let Some(m) = metrics {
                let hits = paint_popup(hwnd, hdc, &m);
                STATE.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(st) = g.as_mut() {
                            st.popup_hits = hits;
                        }
                    }
                });
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_popup(hwnd: HWND, hdc: windows::Win32::Graphics::Gdi::HDC, m: &SystemMetrics) -> Vec<HitZone> {
    let mut hits: Vec<HitZone> = Vec::new();
    let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    let s = |px: f32| -> i32 { (px * dpi).round() as i32 };

    let mut rc = RECT::default();
    let _ = GetWindowRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let mem_dc = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp);

    // Card background + crisp border (clipped cleanly by SetWindowRgn)
    let bg = CreateSolidBrush(rgb([20, 24, 34]));
    let full = RECT { left: 0, top: 0, right: w, bottom: h };
    FillRect(mem_dc, &full, bg);
    let _ = DeleteObject(bg);

    // Top header band
    let header_h = s(38.0);
    let hdr_brush = CreateSolidBrush(rgb([27, 33, 48]));
    let hdr_rc = RECT { left: 0, top: 0, right: w, bottom: header_h };
    FillRect(mem_dc, &hdr_rc, hdr_brush);
    let _ = DeleteObject(hdr_brush);

    // Outer subtle border
    let border_pen = CreatePen(PS_SOLID, 1, rgb([52, 62, 84]));
    let null_brush = CreateSolidBrush(rgb([20, 24, 34]));
    let _ = DeleteObject(null_brush);
    let old_pen = SelectObject(mem_dc, border_pen);
    let _ = RoundRect(mem_dc, 0, 0, w, h, s(16.0), s(16.0));
    // Re-fill inner surface cleanly over RoundRect interior
    let inner_bg = CreateSolidBrush(rgb([20, 24, 34]));
    let inner_rc = RECT { left: 1, top: header_h, right: w - 1, bottom: h - 1 };
    FillRect(mem_dc, &inner_rc, inner_bg);
    let _ = DeleteObject(inner_bg);
    let hdr_inner = CreateSolidBrush(rgb([27, 33, 48]));
    let hdr_inner_rc = RECT { left: 1, top: 1, right: w - 1, bottom: header_h };
    FillRect(mem_dc, &hdr_inner_rc, hdr_inner);
    let _ = DeleteObject(hdr_inner);

    // Fonts: Header bold, Section label, Body regular
    let make_font = |pt: f32, weight: i32| {
        CreateFontW(
            -s(pt),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32,
            w!("Microsoft YaHei UI"),
        )
    };
    let font_title = make_font(13.5, FW_BOLD.0 as i32);
    let font_sec = make_font(11.5, FW_SEMIBOLD.0 as i32);
    let font_body = make_font(12.5, FW_MEDIUM.0 as i32);

    SetBkMode(mem_dc, TRANSPARENT);
    let pad = s(14.0);

    // Header text
    let old_font = SelectObject(mem_dc, font_title);
    let mut r_hdr_l = RECT { left: pad, top: 0, right: w - pad, bottom: header_h };
    draw_utf8_flags(mem_dc, "TrayS-RS 硬件监视", &mut r_hdr_l, rgb([96, 165, 250]), DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let short_gpu = m
        .gpu_name
        .replace("AMD Radeon ", "")
        .replace("Intel(R) ", "")
        .replace("NVIDIA GeForce ", "");
    SelectObject(mem_dc, font_sec);
    let mut r_hdr_r = RECT { left: pad, top: 0, right: w - pad, bottom: header_h };
    draw_utf8_flags(mem_dc, &short_gpu, &mut r_hdr_r, rgb([148, 163, 184]), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);

    // Progress bar helper
    let draw_bar = |y: i32, label: &str, val_str: &str, pct: f32, fill_rgb: [u8; 3]| {
        SelectObject(mem_dc, font_body);
        let mut rl = RECT { left: pad, top: y, right: w - pad, bottom: y + s(18.0) };
        draw_utf8_flags(mem_dc, label, &mut rl, rgb([203, 213, 225]), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        let mut rr = RECT { left: pad, top: y, right: w - pad, bottom: y + s(18.0) };
        draw_utf8_flags(mem_dc, val_str, &mut rr, rgb(fill_rgb), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);

        let bar_y = y + s(21.0);
        let bar_h = s(5.0);
        let bar_w = w - pad * 2;
        let track_b = CreateSolidBrush(rgb([38, 46, 64]));
        let track_rc = RECT { left: pad, top: bar_y, right: pad + bar_w, bottom: bar_y + bar_h };
        FillRect(mem_dc, &track_rc, track_b);
        let _ = DeleteObject(track_b);

        let fill_w = ((bar_w as f32) * (pct.clamp(0.0, 100.0) / 100.0)).round() as i32;
        if fill_w > 0 {
            let fill_b = CreateSolidBrush(rgb(fill_rgb));
            let fill_rc = RECT { left: pad, top: bar_y, right: pad + fill_w, bottom: bar_y + bar_h };
            FillRect(mem_dc, &fill_rc, fill_b);
            let _ = DeleteObject(fill_b);
        }
    };

    let mut y = header_h + s(10.0);
    let cpu_val = match m.cpu_temp_c {
        Some(t) => format!("{:.0}°C · {:.1}%", t, m.cpu_usage),
        None => format!("{:.1}%", m.cpu_usage),
    };
    draw_bar(y, "CPU 状态", &cpu_val, m.cpu_usage, [59, 130, 246]);
    y += s(34.0);
    draw_bar(
        y,
        "内存使用",
        &format!("{:.1} / {:.1} GB ({:.0}%)", m.mem_used_gb, m.mem_total_gb, m.mem_usage),
        m.mem_usage,
        [168, 85, 247],
    );
    y += s(34.0);
    let gpu_u = m.gpu_usage.unwrap_or(0.0);
    let mut gpu_parts: Vec<String> = Vec::new();
    if let Some(v) = m.gpu_temp_c {
        gpu_parts.push(format!("{:.0}°C", v));
    }
    if let Some(v) = m.gpu_hotspot_c {
        gpu_parts.push(format!("热点 {:.0}°C", v));
    }
    if let Some(v) = m.gpu_power_w {
        gpu_parts.push(format!("{:.0}W", v));
    }
    if m.gpu_temp_c.is_none() {
        if let Some(mb) = m.gpu_vram_mb {
            gpu_parts.push(format!("显存 {} MB", mb));
        }
    }
    gpu_parts.push(format!("{:.0}%", gpu_u));
    let gpu_info = gpu_parts.join(" · ");
    let gpu_col = if m.gpu_temp_c.unwrap_or(0.0) >= 85.0 {
        [248, 113, 113]
    } else if m.gpu_temp_c.unwrap_or(0.0) >= 68.0 {
        [251, 191, 36]
    } else {
        [52, 211, 153]
    };
    draw_bar(y, "GPU 状态", &gpu_info, gpu_u, gpu_col);
    y += s(36.0);

    // Hairline divider helper
    let draw_divider = |yy: i32| {
        let div_b = CreateSolidBrush(rgb([42, 50, 68]));
        let div_rc = RECT { left: pad, top: yy, right: w - pad, bottom: yy + 1 };
        FillRect(mem_dc, &div_rc, div_b);
        let _ = DeleteObject(div_b);
    };

    // Section: Top 5 CPU (with clickable End Task X + row click -> Taskmgr)
    draw_divider(y);
    y += s(6.0);
    SelectObject(mem_dc, font_sec);
    let mut r_s1 = RECT { left: pad, top: y, right: w - pad, bottom: y + s(16.0) };
    draw_utf8_flags(mem_dc, "CPU 占用 Top 5  (点击打开任务管理器 · ✕ 结束)", &mut r_s1, rgb([148, 163, 184]), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    y += s(18.0);

    SelectObject(mem_dc, font_body);
    let kill_w = s(18.0);
    let val_col_w = s(70.0);
    let row_h = s(20.0);
    for (idx, p) in m.top_cpu_procs.iter().take(5).enumerate() {
        let row_rc = RECT { left: pad - s(4.0), top: y, right: w - pad + s(4.0), bottom: y + row_h };
        if idx % 2 == 1 {
            let stripe = CreateSolidBrush(rgb([26, 31, 44]));
            FillRect(mem_dc, &row_rc, stripe);
            let _ = DeleteObject(stripe);
        }
        hits.push(HitZone { rect: row_rc, action: PopupAction::OpenTaskmgr });
        let mut rn = RECT { left: pad, top: y, right: w - pad - val_col_w - kill_w, bottom: y + row_h };
        draw_utf8_flags(mem_dc, &p.name, &mut rn, rgb([226, 232, 240]), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut rv = RECT { left: w - pad - val_col_w - kill_w, top: y, right: w - pad - kill_w - s(4.0), bottom: y + row_h };
        let vc = if p.cpu_pct >= 20.0 { rgb([251, 191, 36]) } else { rgb([96, 165, 250]) };
        draw_utf8_flags(mem_dc, &format!("{:.1}%", p.cpu_pct), &mut rv, vc, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let mut rx = RECT { left: w - pad - kill_w, top: y, right: w - pad, bottom: y + row_h };
        draw_utf8_flags(mem_dc, "✕", &mut rx, rgb([148, 163, 184]), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        hits.push(HitZone { rect: rx, action: PopupAction::KillPid(p.pid) });
        y += row_h;
    }

    // Section: Top 5 Memory (with clickable End Task X + row click -> Perfmon)
    y += s(5.0);
    draw_divider(y);
    y += s(6.0);
    SelectObject(mem_dc, font_sec);
    let mut r_s2 = RECT { left: pad, top: y, right: w - pad, bottom: y + s(16.0) };
    draw_utf8_flags(mem_dc, "内存占用 Top 5  (点击打开资源监视器 · ✕ 结束)", &mut r_s2, rgb([148, 163, 184]), DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    y += s(18.0);

    SelectObject(mem_dc, font_body);
    for (idx, p) in m.top_mem_procs.iter().take(5).enumerate() {
        let row_rc = RECT { left: pad - s(4.0), top: y, right: w - pad + s(4.0), bottom: y + row_h };
        if idx % 2 == 1 {
            let stripe = CreateSolidBrush(rgb([26, 31, 44]));
            FillRect(mem_dc, &row_rc, stripe);
            let _ = DeleteObject(stripe);
        }
        hits.push(HitZone { rect: row_rc, action: PopupAction::OpenPerfmon });
        let mut rn = RECT { left: pad, top: y, right: w - pad - val_col_w - kill_w, bottom: y + row_h };
        draw_utf8_flags(mem_dc, &p.name, &mut rn, rgb([226, 232, 240]), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut rv = RECT { left: w - pad - val_col_w - kill_w, top: y, right: w - pad - kill_w - s(4.0), bottom: y + row_h };
        draw_utf8_flags(mem_dc, &format!("{:.0} MB", p.mem_mb), &mut rv, rgb([192, 132, 252]), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        let mut rx = RECT { left: w - pad - kill_w, top: y, right: w - pad, bottom: y + row_h };
        draw_utf8_flags(mem_dc, "✕", &mut rx, rgb([148, 163, 184]), DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        hits.push(HitZone { rect: rx, action: PopupAction::KillPid(p.pid) });
        y += row_h;
    }

    // Section: Logical Drives Free Space (click to open drive in Explorer!)
    if !m.drives.is_empty() {
        y += s(6.0);
        draw_divider(y);
        y += s(6.0);
        SelectObject(mem_dc, font_sec);
        let cnt = m.drives.len().min(5) as i32;
        let dw = (w - pad * 2) / cnt.max(1);
        for (i, d) in m.drives.iter().take(5).enumerate() {
            let mut dr = RECT {
                left: pad + (i as i32) * dw,
                top: y,
                right: pad + ((i as i32) + 1) * dw - s(4.0),
                bottom: y + s(20.0),
            };
            let label = format!("{} {:.0}G", d.letter, d.free_gb);
            let col = if d.free_gb < 15.0 { rgb([251, 191, 36]) } else { rgb([148, 163, 184]) };
            draw_utf8_flags(mem_dc, &label, &mut dr, col, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            hits.push(HitZone { rect: dr, action: PopupAction::OpenDrive(d.letter.clone()) });
        }
        y += s(24.0);
    }

    // Bottom Quick Action Bar (matches original TrayS quick controls!)
    let bar_top = (h - s(34.0)).max(y + s(4.0));
    draw_divider(bar_top);
    SelectObject(mem_dc, font_sec);
    let btns: [(&str, COLORREF, PopupAction); 5] = [
        ("⚙ 设置", rgb([96, 165, 250]), PopupAction::OpenSettings),
        ("🌐 网络", rgb([203, 213, 225]), PopupAction::OpenNetCpl),
        ("💻 管理", rgb([203, 213, 225]), PopupAction::OpenCompmgmt),
        ("⚡ 电源", rgb([203, 213, 225]), PopupAction::OpenPowerCpl),
        ("✕ 退出", rgb([248, 113, 113]), PopupAction::ExitApp),
    ];
    let bw = (w - pad * 2) / (btns.len() as i32);
    for (i, (label, col, act)) in btns.into_iter().enumerate() {
        let mut br = RECT {
            left: pad + (i as i32) * bw,
            top: bar_top + s(4.0),
            right: pad + ((i as i32) + 1) * bw,
            bottom: h - s(4.0),
        };
        draw_utf8_flags(mem_dc, label, &mut br, col, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        hits.push(HitZone { rect: br, action: act });
    }

    SelectObject(mem_dc, old_font);
    SelectObject(mem_dc, old_pen);
    let _ = DeleteObject(font_title);
    let _ = DeleteObject(font_sec);
    let _ = DeleteObject(font_body);
    let _ = DeleteObject(border_pen);

    let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem_dc);
    hits
}

unsafe fn draw_utf8(hdc: windows::Win32::Graphics::Gdi::HDC, text: &str, rect: &mut RECT, color: COLORREF) {
    draw_utf8_flags(hdc, text, rect, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP);
}

unsafe fn draw_utf8_flags(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    rect: &mut RECT,
    color: COLORREF,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    if text.is_empty() {
        return;
    }
    SetTextColor(hdc, color);
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    let len = wide.len();
    // Reserve trailing NUL + ellipsis slack so USER32!DrawTextW never reads/writes out of bounds
    wide.extend_from_slice(&[0, 0, 0, 0]);
    let _ = DrawTextW(hdc, &mut wide[..len], rect, flags);
}
