//! Win32 only: inspect the foreground window and position our own HWNDs. No hooks into LoL.
use super::logic::Rect;
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use winapi::shared::minwindef::{LPARAM, LRESULT, UINT, WPARAM};
use winapi::shared::windef::{HWND, POINT, RECT};
use winapi::um::commctrl::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use winapi::um::handleapi::CloseHandle;
use winapi::um::processthreadsapi::OpenProcess;
use winapi::um::shellscalingapi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use winapi::um::winbase::QueryFullProcessImageNameW;
use winapi::um::winnt::PROCESS_QUERY_LIMITED_INFORMATION;
use winapi::um::winuser::*;

#[derive(Default)]
pub(super) struct Foreground {
    // Recheck occasionally even when Windows recycles an HWND/PID.
    last: Option<(HWND, u32, Instant, bool)>,
}

pub(super) struct Anchor {
    pub client: Rect,
    pub window_left: i32,
    pub work: Rect,
    pub dpi: i32,
}

impl Foreground {
    pub fn anchor(&mut self, now: Instant) -> Option<Anchor> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() || IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
                return None;
            }
            let mut pid = 0;
            if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
                return None;
            }
            let is_lol = match self.last {
                Some((window, cached_pid, at, is_lol))
                    if window == hwnd && cached_pid == pid && now - at < Duration::from_secs(5) =>
                {
                    is_lol
                }
                _ => {
                    let is_lol = is_lol_process(pid);
                    self.last = Some((hwnd, pid, now, is_lol));
                    is_lol
                }
            };
            if !is_lol {
                return None;
            }

            // Do not anchor widgets to a transient owned dialog or tooltip.
            let owner = GetAncestor(hwnd, GA_ROOTOWNER);
            let mut owner_pid = 0;
            if !owner.is_null() {
                GetWindowThreadProcessId(owner, &mut owner_pid);
            }
            let target = if owner_pid == pid && IsIconic(owner) == 0 && IsWindowVisible(owner) != 0
            {
                owner
            } else {
                hwnd
            };
            let mut rect: RECT = std::mem::zeroed();
            let mut origin = POINT { x: 0, y: 0 };
            if GetClientRect(target, &mut rect) == 0 || ClientToScreen(target, &mut origin) == 0 {
                return None;
            }
            let client = Rect {
                x: origin.x,
                y: origin.y,
                w: rect.right,
                h: rect.bottom,
            };
            let window_left = if GetWindowRect(target, &mut rect) != 0 {
                rect.left
            } else {
                client.x
            };
            let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if monitor.is_null() || GetMonitorInfoW(monitor, &mut mi) == 0 {
                return None;
            }
            let work = from_rect(mi.rcWork);
            let (mut dpi, mut dy) = (0, 0);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy) < 0 || dpi == 0 {
                dpi = GetDpiForWindow(target).max(96);
            }
            Some(Anchor {
                client,
                window_left,
                work,
                dpi: dpi as i32,
            })
        }
    }
}

fn is_lol_process(pid: u32) -> bool {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut path = [0u16; 32768];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        ok && String::from_utf16_lossy(&path[..len as usize])
            .rsplit(['\\', '/'])
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("LeagueClientUx.exe"))
    }
}

pub(super) fn hwnd(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as HWND),
        _ => None,
    }
}

const SUBCLASS: usize = 1;

unsafe extern "system" fn no_activate(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    match msg {
        // GPUI otherwise returns MA_ACTIVATE. MA_NOACTIVATE preserves the button press.
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_NCDESTROY => {
            RemoveWindowSubclass(hwnd, Some(no_activate), SUBCLASS);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
}

pub(super) fn prepare(hwnd: HWND) -> bool {
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let flags = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            ((style & !WS_EX_APPWINDOW) | flags) as i32,
        );
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        style & (flags | WS_EX_APPWINDOW) == flags
            && SetWindowSubclass(hwnd, Some(no_activate), SUBCLASS, 0) != 0
    }
}

pub(super) fn visible(hwnd: HWND) -> bool {
    // SAFETY: HWND comes from a live window on the GPUI thread.
    unsafe { IsWindowVisible(hwnd) != 0 }
}

pub(super) fn needs_follow(hwnd: HWND, rect: Option<Rect>) -> bool {
    if let Some(rect) = rect {
        let mut actual: RECT = unsafe { std::mem::zeroed() };
        !visible(hwnd)
            || unsafe { GetWindowRect(hwnd, &mut actual) == 0 }
            || from_rect(actual) != rect
    } else {
        visible(hwnd)
    }
}

pub(super) fn follow(hwnd: HWND, rect: Option<Rect>) {
    unsafe {
        let visible = visible(hwnd);
        let Some(rect) = rect else {
            if visible {
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                );
            }
            return;
        };
        let mut actual: RECT = std::mem::zeroed();
        // Commit the location first, giving WM_DPICHANGED time to apply the backend's
        // suggested bounds. Reapply the desired physical bounds if that changed them.
        let mut flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if visible {
            flags |= SWP_NOZORDER;
        }
        if SetWindowPos(hwnd, HWND_TOPMOST, rect.x, rect.y, rect.w, rect.h, flags) == 0 {
            return;
        }
        if !visible || (GetWindowRect(hwnd, &mut actual) != 0 && from_rect(actual) != rect) {
            SetWindowPos(hwnd, HWND_TOPMOST, rect.x, rect.y, rect.w, rect.h, flags);
        }
        if !visible {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

pub(super) fn hovered(hwnd: HWND, rect: Rect) -> bool {
    unsafe {
        let mut point = POINT { x: 0, y: 0 };
        IsWindowVisible(hwnd) != 0
            && GetCursorPos(&mut point) != 0
            && point.x >= rect.x
            && point.x < rect.x + rect.w
            && point.y >= rect.y
            && point.y < rect.y + rect.h
            && WindowFromPoint(point) == hwnd
    }
}

fn from_rect(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}
