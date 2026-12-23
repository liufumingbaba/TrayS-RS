use crate::config::{AccentMode, AppConfig, IconPosition, TaskbarStyleState};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use windows::core::{s, w, Interface, PCWSTR, VARIANT};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, HMONITOR, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::Accessibility::{
    AccessibleChildren, AccessibleObjectFromWindow, IAccessible,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetWindowLongW, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST, OBJID_WINDOW,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_TOOLWINDOW,
};

const WCA_ACCENT_POLICY: u32 = 19;
const STATE_SYSTEM_INVISIBLE: i32 = 0x0000_8000;
const ROLE_SYSTEM_TOOLBAR: i32 = 22;
const ROLE_SYSTEM_PUSHBUTTON: i32 = 0x2b;
const ROLE_SYSTEM_MENUITEM_OR_SPLIT: i32 = 0x39;

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type FnSetWindowCompositionAttribute =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

pub struct TaskbarManager {
    set_wca: Option<FnSetWindowCompositionAttribute>,
    last_icons_w: HashMap<isize, i32>,
    last_style: HashMap<isize, (u32, u32)>,
}

impl TaskbarManager {
    pub fn new() -> Self {
        let set_wca = unsafe {
            GetModuleHandleW(w!("user32.dll"))
                .ok()
                .and_then(|h| GetProcAddress(h, s!("SetWindowCompositionAttribute")))
                .map(|p| std::mem::transmute(p))
        };
        Self {
            set_wca,
            last_icons_w: HashMap::new(),
            last_style: HashMap::new(),
        }
    }

    pub fn clear_caches(&mut self) {
        self.last_icons_w.clear();
        self.last_style.clear();
    }

    pub fn primary_tray_hwnd() -> Option<HWND> {
        unsafe {
            let h = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
            if h.0.is_null() { None } else { Some(h) }
        }
    }

    fn all_taskbars() -> Vec<(HWND, bool)> {
        let mut list = Vec::new();
        if let Some(primary) = Self::primary_tray_hwnd() {
            list.push((primary, true));
        }
        unsafe {
            let mut prev = HWND::default();
            for _ in 0..8 {
                match FindWindowExW(HWND::default(), prev, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) {
                    Ok(h) if !h.0.is_null() => {
                        list.push((h, false));
                        prev = h;
                    }
                    _ => break,
                }
            }
        }
        list
    }

    fn has_maximized_window_on_monitor(target_mon: HMONITOR) -> bool {
        struct SearchCtx {
            target: HMONITOR,
            found: bool,
        }
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut SearchCtx);
            if ctx.found {
                return BOOL(0);
            }
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
                return BOOL(1);
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }
            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return BOOL(1);
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if mon == ctx.target {
                ctx.found = true;
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut ctx = SearchCtx {
            target: target_mon,
            found: false,
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut SearchCtx as isize));
        }
        ctx.found
    }

    fn apply_accent(&mut self, hwnd: HWND, state: &TaskbarStyleState, force: bool) {
        let Some(func) = self.set_wca else { return };
        let (accent_state, flags) = match state.mode {
            AccentMode::Default => (0u32, 0u32),
            AccentMode::Transparent => (2u32, 2u32),
            AccentMode::Blur => (3u32, 2u32),
            AccentMode::Acrylic => (4u32, 2u32),
        };
        let [r, g, b, mut a] = state.color;
        if state.mode == AccentMode::Acrylic && a == 0 {
            // Windows 10 DWM renders solid black if Acrylic alpha == 0
            a = 1;
        }
        let abgr: u32 = ((a as u32) << 24) | ((b as u32) << 16) | ((g as u32) << 8) | (r as u32);

        let key = hwnd.0 as isize;
        if !force && self.last_style.get(&key) == Some(&(accent_state, abgr)) {
            // Still periodically re-apply for Transparent/Blur/Acrylic since Explorer can reset it on focus change
            if accent_state == 0 {
                return;
            }
        }
        self.last_style.insert(key, (accent_state, abgr));

        let mut policy = AccentPolicy {
            accent_state,
            accent_flags: flags,
            gradient_color: abgr,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
            cb_data: size_of::<AccentPolicy>(),
        };
        unsafe {
            let _ = func(hwnd, &mut data);
        }
    }

    pub fn tick(&mut self, cfg: &AppConfig, monitor_widget_width: i32, force: bool) {
        let taskbars = Self::all_taskbars();
        for (tray_hwnd, is_primary) in taskbars {
            if cfg.taskbar.enabled {
                let mon = unsafe { MonitorFromWindow(tray_hwnd, MONITOR_DEFAULTTONEAREST) };
                let maximized = Self::has_maximized_window_on_monitor(mon);
                let style = if maximized {
                    &cfg.taskbar.maximized
                } else {
                    &cfg.taskbar.normal
                };
                self.apply_accent(tray_hwnd, style, force);
            } else if force {
                let def = TaskbarStyleState {
                    mode: AccentMode::Default,
                    color: [0, 0, 0, 0],
                };
                self.apply_accent(tray_hwnd, &def, true);
            }

            if cfg.taskbar.keep_topmost && is_primary {
                unsafe {
                    let _ = SetWindowPos(
                        tray_hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        0,
                        0,
                        swp_nomove_or_size_noactivate(),
                    );
                }
            }

            self.update_icon_position(
                tray_hwnd,
                is_primary,
                cfg.taskbar.icon_position,
                if cfg.monitor.enabled && !cfg.monitor.floating && is_primary {
                    (monitor_widget_width, cfg.monitor.position_left)
                } else {
                    (0, true)
                },
            );
        }
    }

    fn update_icon_position(
        &mut self,
        tray_hwnd: HWND,
        is_primary: bool,
        pos: IconPosition,
        monitor_reserve: (i32, bool),
    ) {
        unsafe {
            let (task_wnd, task_list_wnd) = if is_primary {
                let Ok(rebar) = FindWindowExW(tray_hwnd, HWND::default(), w!("ReBarWindow32"), PCWSTR::null()) else { return };
                let Ok(task_sw) = FindWindowExW(rebar, HWND::default(), w!("MSTaskSwWClass"), PCWSTR::null()) else { return };
                let Ok(task_list) = FindWindowExW(task_sw, HWND::default(), w!("MSTaskListWClass"), PCWSTR::null()) else { return };
                (task_sw, task_list)
            } else {
                let Ok(worker) = FindWindowExW(tray_hwnd, HWND::default(), w!("WorkerW"), PCWSTR::null()) else { return };
                let Ok(task_list) = FindWindowExW(worker, HWND::default(), w!("MSTaskListWClass"), PCWSTR::null()) else { return };
                (worker, task_list)
            };

            let mut tray_rc = RECT::default();
            let mut task_rc = RECT::default();
            if GetWindowRect(tray_hwnd, &mut tray_rc).is_err() || GetWindowRect(task_wnd, &mut task_rc).is_err() {
                return;
            }
            let tray_w = tray_rc.right - tray_rc.left;
            let tray_h = tray_rc.bottom - tray_rc.top;
            if tray_w < tray_h {
                // Vertical taskbar: keep default to avoid clipping
                return;
            }

            let key = task_list_wnd.0 as isize;
            let target_x = match pos {
                IconPosition::Default => {
                    if monitor_reserve.0 > 0 && monitor_reserve.1 {
                        monitor_reserve.0 + 4
                    } else {
                        0
                    }
                }
                IconPosition::Center | IconPosition::Right => {
                    let icons_w = match measure_taskbar_icons_width(task_list_wnd) {
                        Some(w) if w > 0 => {
                            self.last_icons_w.insert(key, w);
                            w
                        }
                        _ => match self.last_icons_w.get(&key).copied() {
                            Some(w) if w > 0 => w,
                            _ => {
                                // Even if MSAA isn't ready yet, never let icons overlap the left monitor widget
                                if monitor_reserve.0 > 0 && monitor_reserve.1 {
                                    monitor_reserve.0 + 6
                                } else {
                                    return;
                                }
                            }
                        },
                    };
                    let task_w = task_rc.right - task_rc.left;
                    let left_bound = if monitor_reserve.0 > 0 && monitor_reserve.1 {
                        monitor_reserve.0 + 6
                    } else {
                        0
                    };
                    let right_reserve = if monitor_reserve.0 > 0 && !monitor_reserve.1 {
                        monitor_reserve.0 + 6
                    } else {
                        0
                    };
                    let max_x = (task_w - icons_w - right_reserve).max(left_bound);

                    if pos == IconPosition::Right {
                        max_x
                    } else {
                        let screen_center_in_task = (tray_rc.left + tray_w / 2) - task_rc.left - icons_w / 2;
                        screen_center_in_task.clamp(left_bound, max_x)
                    }
                }
            };

            // Compare against the ACTUAL live window position of MSTaskListWClass,
            // because Explorer resets MSTaskListWClass back to x=0 whenever apps open/close/flash!
            let mut list_rc = RECT::default();
            let current_x = if GetWindowRect(task_list_wnd, &mut list_rc).is_ok() {
                list_rc.left - task_rc.left
            } else {
                i32::MIN
            };
            if current_x == target_x {
                return;
            }

            let _ = SetWindowPos(
                task_list_wnd,
                HWND::default(),
                target_x,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }

    pub fn restore_all(&mut self) {
        let taskbars = Self::all_taskbars();
        let def = TaskbarStyleState {
            mode: AccentMode::Default,
            color: [0, 0, 0, 0],
        };
        for (tray_hwnd, is_primary) in taskbars {
            self.apply_accent(tray_hwnd, &def, true);
            self.update_icon_position(tray_hwnd, is_primary, IconPosition::Default, (0, false));
        }
    }
}

fn swp_nomove_or_size_noactivate() -> windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS {
    windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE
}

/// Leak-free RAII measurement of taskbar icon strip width via MSAA (`IAccessible`).
unsafe fn measure_taskbar_icons_width(task_list_hwnd: HWND) -> Option<i32> {
    let mut ptr_acc: *mut c_void = std::ptr::null_mut();
    AccessibleObjectFromWindow(
        task_list_hwnd,
        OBJID_WINDOW.0 as u32,
        &IAccessible::IID,
        &mut ptr_acc,
    )
    .ok()?;
    if ptr_acc.is_null() {
        return None;
    }
    // Wrap raw COM pointer into RAII IAccessible (auto-Release on drop!)
    let root: IAccessible = IAccessible::from_raw(ptr_acc);
    let toolbar = find_toolbar_child(&root, 0).unwrap_or(root);

    let child_count = toolbar.accChildCount().ok()?;
    if child_count <= 0 || child_count > 128 {
        return None;
    }

    // RAII VARIANT array (every element auto-VariantClear on drop!)
    let mut children: Vec<VARIANT> = (0..child_count).map(|_| VARIANT::default()).collect();
    let mut obtained: i32 = 0;
    if AccessibleChildren(&toolbar, 0, &mut children, &mut obtained).is_err() {
        return None;
    }

    let mut min_left = i32::MAX;
    let mut max_right = i32::MIN;
    for child in children.iter().take(obtained.max(0) as usize) {
        if let Ok(state) = toolbar.get_accState(child) {
            let state_val = variant_to_i32(&state);
            if (state_val & STATE_SYSTEM_INVISIBLE) != 0 {
                continue;
            }
        }
        if let Ok(role) = toolbar.get_accRole(child) {
            let role_val = variant_to_i32(&role);
            if role_val == ROLE_SYSTEM_PUSHBUTTON || role_val == ROLE_SYSTEM_MENUITEM_OR_SPLIT {
                let (mut left, mut top, mut width, mut height) = (0i32, 0i32, 0i32, 0i32);
                if toolbar.accLocation(&mut left, &mut top, &mut width, &mut height, child).is_ok() {
                    if width > 0 {
                        min_left = min_left.min(left);
                        max_right = max_right.max(left + width);
                    }
                }
            }
        }
    }
    if max_right > min_left {
        Some(max_right - min_left)
    } else {
        None
    }
}

unsafe fn find_toolbar_child(acc: &IAccessible, depth: u8) -> Option<IAccessible> {
    if depth > 4 {
        return None;
    }
    let self_var = variant_i4(0);
    if let Ok(role) = acc.get_accRole(&self_var) {
        if variant_to_i32(&role) == ROLE_SYSTEM_TOOLBAR {
            return Some(acc.clone());
        }
    }
    let count = acc.accChildCount().ok()?;
    if count <= 0 || count > 32 {
        return None;
    }
    let mut children: Vec<VARIANT> = (0..count).map(|_| VARIANT::default()).collect();
    let mut obtained = 0i32;
    if AccessibleChildren(acc, 0, &mut children, &mut obtained).is_err() {
        return None;
    }
    for child in children.iter().take(obtained.max(0) as usize) {
        if let Ok(disp) = windows::Win32::System::Com::IDispatch::try_from(child) {
            if let Ok(child_acc) = disp.cast::<IAccessible>() {
                if let Some(found) = find_toolbar_child(&child_acc, depth + 1) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn variant_i4(v: i32) -> VARIANT {
    VARIANT::from(v)
}

fn variant_to_i32(v: &VARIANT) -> i32 {
    i32::try_from(v).unwrap_or(0)
}
