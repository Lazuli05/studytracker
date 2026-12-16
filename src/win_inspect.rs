use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::time::Instant;

use windows::core::{PCWSTR, VARIANT};
use windows::Win32::Foundation::{BOOL, CloseHandle, FILETIME, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, MonitorFromRect, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST, SRCCOPY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationValuePattern, TreeScope_Subtree,
    UIA_AutomationIdPropertyId, UIA_ControlTypePropertyId, UIA_EditControlTypeId,
    UIA_ToolBarControlTypeId, UIA_ValuePatternId,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOWNORMAL,
};

use crate::models::WindowInfo;

pub const THUMB_W: usize = 64;
pub const THUMB_H: usize = 36;
pub const THUMB_LEN: usize = THUMB_W * THUMB_H;

pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub thumb: [u8; THUMB_LEN],
    pub capture_ms: u32,
}

pub struct WindowsInspector {
    uia: Option<IUIAutomation>,
    last_cursor: std::cell::Cell<Option<(i32, i32)>>,
    last_mouse_active: std::cell::Cell<Instant>,
}

impl WindowsInspector {
    /// Must be called on the dedicated tracker thread so COM stays initialized on that thread.
    pub fn new() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
            let init_pos = get_cursor_pos();
            Self {
                uia,
                last_cursor: std::cell::Cell::new(init_pos),
                last_mouse_active: std::cell::Cell::new(Instant::now()),
            }
        }
    }

    /// Tracks seconds since last meaningful mouse movement (>= 3px) or mouse button click.
    fn sample_mouse_idle_secs(&self) -> u64 {
        let mut mouse_moved_or_clicked = false;

        if let Some((x, y)) = get_cursor_pos() {
            match self.last_cursor.get() {
                Some((lx, ly)) => {
                    if (x - lx).abs() >= 3 || (y - ly).abs() >= 3 {
                        self.last_cursor.set(Some((x, y)));
                        mouse_moved_or_clicked = true;
                    }
                }
                None => {
                    self.last_cursor.set(Some((x, y)));
                }
            }
        }

        if any_mouse_button_used() {
            mouse_moved_or_clicked = true;
        }

        if mouse_moved_or_clicked {
            self.last_mouse_active.set(Instant::now());
            return 0;
        }

        let tracked_mouse_idle = self.last_mouse_active.get().elapsed().as_secs();
        let os_idle = get_idle_seconds();
        // If OS was already idle before StudyPulse launched, honor the larger value
        tracked_mouse_idle.max(os_idle)
    }

    pub fn inspect_foreground(&self) -> WindowInfo {
        let idle = self.sample_mouse_idle_secs();
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                let mut info = WindowInfo::default();
                info.idle_secs = idle;
                return info;
            }
            self.inspect_hwnd(hwnd, idle)
        }
    }

    fn inspect_hwnd(&self, hwnd: HWND, idle_secs: u64) -> WindowInfo {
        let mut info = WindowInfo::default();
        info.idle_secs = idle_secs;
        info.hwnd = hwnd.0 as isize;

        unsafe {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            info.pid = pid;

            info.window_title = get_window_title(hwnd);
            let (proc_name, proc_path) = get_process_name_and_path(pid);
            info.process_name = proc_name;
            info.process_path = proc_path;
            info.is_browser = is_browser_process(&info.process_name);
            info.clean_title = strip_browser_suffix(&info.window_title);

            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                info.rect = [rect.left, rect.top, rect.right, rect.bottom];
            }

            if info.is_browser {
                if let Some(raw_url) = self.extract_browser_url(hwnd, &info.process_name) {
                    let (domain, path, normalized) = parse_url_parts(&raw_url);
                    info.url_full = Some(normalized);
                    info.url_domain = domain;
                    info.url_path = path;
                }
                if info.url_domain.is_none() {
                    if let Some((dom, path)) = infer_domain_from_title(&info.clean_title) {
                        info.url_domain = Some(dom.to_string());
                        info.url_path = path.map(String::from);
                    }
                }
            }
        }
        info
    }

    /// Returns all meaningfully visible (unoccluded >= 10% area) top-level windows on the active
    /// monitor in front-to-back Z-order, so split-screen combinations are inspected accurately.
    pub fn inspect_visible_windows(&self, fg: &WindowInfo) -> Vec<WindowInfo> {
        let mon_rect = get_monitor_work_rect(fg.rect);
        let mon_w = (mon_rect[2] - mon_rect[0]).max(1);
        let mon_h = (mon_rect[3] - mon_rect[1]).max(1);

        let hwnds = enum_top_level_visible_hwnds();
        const GW: usize = 32;
        const GH: usize = 18;
        let mut occupied = [false; GW * GH];
        let total_cells = (GW * GH) as f32;

        let mut visible = Vec::with_capacity(4);

        for hwnd in hwnds {
            if visible.len() >= 4 {
                break;
            }
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rc).is_err() } {
                continue;
            }
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w < 220 || h < 180 {
                continue;
            }
            // Intersect with active monitor work area
            let il = rc.left.max(mon_rect[0]);
            let it = rc.top.max(mon_rect[1]);
            let ir = rc.right.min(mon_rect[2]);
            let ib = rc.bottom.min(mon_rect[3]);
            if ir - il < 160 || ib - it < 140 {
                continue;
            }

            // Skip Windows shell noise & cloaked background UWP apps
            if is_hwnd_cloaked(hwnd) {
                continue;
            }
            let title = get_window_title(hwnd);
            if title.is_empty() {
                continue;
            }
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            let (proc_name, _) = get_process_name_and_path(pid);
            if is_shell_overlay_window(&proc_name, &title) {
                continue;
            }

            // Compute unoccluded coverage on the 32x18 monitor grid
            let gx0 = (((il - mon_rect[0]) as usize * GW) / (mon_w as usize)).min(GW);
            let gx1 = (((ir - mon_rect[0]) as usize * GW) / (mon_w as usize)).min(GW);
            let gy0 = (((it - mon_rect[1]) as usize * GH) / (mon_h as usize)).min(GH);
            let gy1 = (((ib - mon_rect[1]) as usize * GH) / (mon_h as usize)).min(GH);

            let mut newly_visible = 0u32;
            for gy in gy0..gy1 {
                for gx in gx0..gx1 {
                    let idx = gy * GW + gx;
                    if !occupied[idx] {
                        occupied[idx] = true;
                        newly_visible += 1;
                    }
                }
            }

            let vis_frac = newly_visible as f32 / total_cells;
            let is_fg = (hwnd.0 as isize) == fg.hwnd;
            if vis_frac >= 0.10 || (is_fg && vis_frac >= 0.04) {
                if is_fg {
                    visible.push(fg.clone());
                } else {
                    visible.push(self.inspect_hwnd(hwnd, fg.idle_secs));
                }
            }
        }

        if visible.is_empty() && !fg.process_name.is_empty() {
            visible.push(fg.clone());
        }
        visible
    }

    fn extract_browser_url(&self, hwnd: HWND, proc_name: &str) -> Option<String> {
        let uia = self.uia.as_ref()?;
        let proc_l = proc_name.to_lowercase();
        let is_gecko = matches!(
            proc_l.as_str(),
            "firefox.exe" | "zen.exe" | "waterfox.exe" | "librewolf.exe"
        );

        unsafe {
            let root = uia.ElementFromHandle(hwnd).ok()?;

            // 1. Fast targeted path for Firefox/Gecko: AutomationId == "urlbar-input"
            if is_gecko {
                if let Ok(cond) = uia.CreatePropertyCondition(
                    UIA_AutomationIdPropertyId,
                    &VARIANT::from("urlbar-input"),
                ) {
                    if let Ok(elem) = root.FindFirst(TreeScope_Subtree, &cond) {
                        if let Ok(pat) = elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                            if let Ok(val) = pat.CurrentValue() {
                                let s = val.to_string().trim().to_string();
                                if !s.is_empty() && looks_like_url(&s) {
                                    return Some(s);
                                }
                            }
                        }
                    }
                }
            }

            // 2. Toolbar-scoped Edit search (avoids scanning web page inputs before toolbar!)
            if let Ok(tb_cond) = uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ToolBarControlTypeId.0),
            ) {
                if let Ok(toolbars) = root.FindAll(TreeScope_Subtree, &tb_cond) {
                    let tb_len = toolbars.Length().unwrap_or(0).min(8);
                    if let Ok(edit_cond) = uia.CreatePropertyCondition(
                        UIA_ControlTypePropertyId,
                        &VARIANT::from(UIA_EditControlTypeId.0),
                    ) {
                        for ti in 0..tb_len {
                            let Ok(tb) = toolbars.GetElement(ti) else { continue };
                            let Ok(edits) = tb.FindAll(TreeScope_Subtree, &edit_cond) else { continue };
                            let elen = edits.Length().unwrap_or(0).min(8);
                            for ei in 0..elen {
                                let Ok(elem) = edits.GetElement(ei) else { continue };
                                if let Ok(pat) = elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                                    if let Ok(val) = pat.CurrentValue() {
                                        let s = val.to_string().trim().to_string();
                                        if !s.is_empty() && looks_like_url(&s) {
                                            return Some(s);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 3. Fallback general Edit search (up to 24 edits)
            let condition = uia
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_EditControlTypeId.0),
                )
                .ok()?;

            let edits = root.FindAll(TreeScope_Subtree, &condition).ok()?;
            let len = edits.Length().ok()?.min(24);
            let mut fallback_url: Option<String> = None;

            for i in 0..len {
                let Ok(elem) = edits.GetElement(i) else {
                    continue;
                };
                let name = elem
                    .CurrentName()
                    .map(|b| b.to_string().to_lowercase())
                    .unwrap_or_default();

                let is_address_bar = name.contains("address")
                    || name.contains("search with")
                    || name.contains("url")
                    || name.contains("location");

                let value_pat: Option<IUIAutomationValuePattern> = elem
                    .GetCurrentPatternAs(UIA_ValuePatternId)
                    .ok();

                if let Some(pat) = value_pat {
                    if let Ok(val) = pat.CurrentValue() {
                        let s = val.to_string().trim().to_string();
                        if !s.is_empty() && looks_like_url(&s) {
                            if is_address_bar {
                                return Some(s);
                            }
                            if fallback_url.is_none() {
                                fallback_url = Some(s);
                            }
                        }
                    }
                }
            }

            fallback_url
        }
    }
}

pub fn enable_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Returns the work area [left, top, right, bottom] (excluding taskbar) of the monitor containing `rect`.
pub fn get_monitor_work_rect(rect: [i32; 4]) -> [i32; 4] {
    unsafe {
        let rc = RECT {
            left: rect[0],
            top: rect[1],
            right: rect[2].max(rect[0] + 1),
            bottom: rect[3].max(rect[1] + 1),
        };
        let hmon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let w = mi.rcWork;
            if w.right - w.left >= 320 && w.bottom - w.top >= 240 {
                return [w.left, w.top, w.right, w.bottom];
            }
        }
        let pw = GetSystemMetrics(SM_CXSCREEN).max(640);
        let ph = GetSystemMetrics(SM_CYSCREEN).max(480);
        [0, 0, pw, (ph - 48).max(240)]
    }
}

fn enum_top_level_visible_hwnds() -> Vec<HWND> {
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
            let list = &mut *(lparam.0 as *mut Vec<HWND>);
            list.push(hwnd);
        }
        BOOL(1)
    }
    let mut list: Vec<HWND> = Vec::with_capacity(64);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut list as *mut Vec<HWND> as isize));
    }
    list
}

fn is_hwnd_cloaked(hwnd: HWND) -> bool {
    unsafe {
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
        {
            return cloaked != 0;
        }
    }
    false
}

fn is_shell_overlay_window(proc_name: &str, title: &str) -> bool {
    let p = proc_name.to_lowercase();
    let t = title.to_lowercase();
    if matches!(
        p.as_str(),
        "searchhost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "textinputhost.exe"
            | "lockapp.exe"
            | "applicationframehost.exe"
    ) && (t.is_empty() || t == "search" || t == "start" || t == "windows input experience")
    {
        return true;
    }
    if p == "explorer.exe"
        && (t == "program manager"
            || t == "task switching"
            || t.contains("taskbar")
            || t.contains("flyout")
            || t == "popuphost")
    {
        return true;
    }
    false
}

/// Always captures the FULL active monitor work area (excluding taskbar).
/// When `crop_top_browser_chrome` is true, crops off the top browser tab/bookmarks strip (~125px)
/// so inactive background tabs never contaminate on-screen OCR.
pub fn capture_fullscreen_bgra(
    active_rect: [i32; 4],
    max_width: u32,
    crop_top_browser_chrome: bool,
) -> Option<CapturedFrame> {
    let t0 = Instant::now();
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(GetSystemMetrics(SM_CXSCREEN));
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(GetSystemMetrics(SM_CYSCREEN));

        let mon = get_monitor_work_rect(active_rect);
        let left = mon[0].max(vx);
        let mut top = mon[1].max(vy);
        let right = mon[2].min(vx + vw);
        let bottom = mon[3].min(vy + vh);

        if right - left < 120 || bottom - top < 120 {
            return None;
        }

        if crop_top_browser_chrome && (bottom - top) > 360 {
            let chrome_crop = ((bottom - top) / 8).clamp(110, 155);
            top += chrome_crop;
        }

        let src_w = (right - left).max(1) as u32;
        let src_h = (bottom - top).max(1) as u32;

        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            ReleaseDC(HWND::default(), screen_dc);
            return None;
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, src_w as i32, src_h as i32);
        if bitmap.is_invalid() {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);
            return None;
        }

        let old_obj = SelectObject(mem_dc, bitmap);
        let blit_ok = BitBlt(
            mem_dc,
            0,
            0,
            src_w as i32,
            src_h as i32,
            screen_dc,
            left,
            top,
            SRCCOPY,
        )
        .is_ok();

        let mut raw = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        let mut got_bits = false;

        if blit_ok {
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: src_w as i32,
                    biHeight: -(src_h as i32), // top-down BGRA
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let scanlines = GetDIBits(
                mem_dc,
                bitmap,
                0,
                src_h,
                Some(raw.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            got_bits = scanlines > 0;
        }

        // Always release all GDI objects cleanly
        SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);

        if !got_bits {
            return None;
        }

        // Build 64x36 grayscale thumbnail directly from full capture
        let thumb = build_gray_thumbnail(&raw, src_w as usize, src_h as usize);

        // Downscale if wider than max_width for ultra-fast OCR + CV
        let (dst_w, dst_h, bgra) = if src_w > max_width {
            let scale = max_width as f32 / src_w as f32;
            let nw = max_width.max(1);
            let nh = ((src_h as f32 * scale).round() as u32).max(1);
            let scaled = downscale_bgra_fast(&raw, src_w as usize, src_h as usize, nw as usize, nh as usize);
            (nw, nh, scaled)
        } else {
            // Ensure alpha = 255 for WinRT Premultiplied SoftwareBitmap
            for px in raw.chunks_exact_mut(4) {
                px[3] = 255;
            }
            (src_w, src_h, raw)
        };

        Some(CapturedFrame {
            width: dst_w,
            height: dst_h,
            bgra,
            thumb,
            capture_ms: t0.elapsed().as_millis() as u32,
        })
    }
}

fn build_gray_thumbnail(bgra: &[u8], w: usize, h: usize) -> [u8; THUMB_LEN] {
    let mut out = [0u8; THUMB_LEN];
    for ty in 0..THUMB_H {
        let sy = (ty * h) / THUMB_H;
        let row_off = sy * w * 4;
        for tx in 0..THUMB_W {
            let sx = (tx * w) / THUMB_W;
            let idx = row_off + sx * 4;
            let b = bgra[idx] as u32;
            let g = bgra[idx + 1] as u32;
            let r = bgra[idx + 2] as u32;
            out[ty * THUMB_W + tx] = ((77 * r + 150 * g + 29 * b) >> 8) as u8;
        }
    }
    out
}

fn downscale_bgra_fast(
    src: &[u8],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
) -> Vec<u8> {
    let mut dst = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let y0 = (y * sh) / dh;
        let y1 = (((y + 1) * sh) / dh).max(y0 + 1).min(sh);
        for x in 0..dw {
            let x0 = (x * sw) / dw;
            let x1 = (((x + 1) * sw) / dw).max(x0 + 1).min(sw);
            let mut sb = 0u32;
            let mut sg = 0u32;
            let mut sr = 0u32;
            let mut count = 0u32;
            let step_y = ((y1 - y0) / 2).max(1);
            let step_x = ((x1 - x0) / 2).max(1);
            let mut sy = y0;
            while sy < y1 {
                let row = sy * sw * 4;
                let mut sx = x0;
                while sx < x1 {
                    let i = row + sx * 4;
                    sb += src[i] as u32;
                    sg += src[i + 1] as u32;
                    sr += src[i + 2] as u32;
                    count += 1;
                    sx += step_x;
                }
                sy += step_y;
            }
            let c = count.max(1);
            let di = (y * dw + x) * 4;
            dst[di] = (sb / c) as u8;
            dst[di + 1] = (sg / c) as u8;
            dst[di + 2] = (sr / c) as u8;
            dst[di + 3] = 255;
        }
    }
    dst
}

/// Encodes a downscaled 24-bit BMP preview (max 480px wide) purely in memory (< 0.5ms, never written to disk).
pub fn encode_preview_bmp(frame: &CapturedFrame, max_width: usize) -> Vec<u8> {
    let sw = frame.width as usize;
    let sh = frame.height as usize;
    if sw == 0 || sh == 0 {
        return Vec::new();
    }
    let (dw, dh, src_bgra) = if sw > max_width {
        let scale = max_width as f32 / sw as f32;
        let nw = max_width.max(1);
        let nh = ((sh as f32 * scale).round() as usize).max(1);
        (nw, nh, downscale_bgra_fast(&frame.bgra, sw, sh, nw, nh))
    } else {
        (sw, sh, frame.bgra.clone())
    };

    let row_stride = (dw * 3 + 3) & !3;
    let img_size = row_stride * dh;
    let file_size = 54 + img_size;
    let mut bmp = vec![0u8; file_size];

    // BITMAPFILEHEADER (14 bytes)
    bmp[0] = b'B';
    bmp[1] = b'M';
    bmp[2..6].copy_from_slice(&(file_size as u32).to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());

    // BITMAPINFOHEADER (40 bytes)
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&(dw as i32).to_le_bytes());
    bmp[22..26].copy_from_slice(&(-(dh as i32)).to_le_bytes()); // top-down
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes()); // planes
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes()); // 24-bit BGR
    bmp[34..38].copy_from_slice(&(img_size as u32).to_le_bytes());

    for y in 0..dh {
        let dst_row = 54 + y * row_stride;
        let src_row = y * dw * 4;
        for x in 0..dw {
            let si = src_row + x * 4;
            let di = dst_row + x * 3;
            bmp[di] = src_bgra[si];
            bmp[di + 1] = src_bgra[si + 1];
            bmp[di + 2] = src_bgra[si + 2];
        }
    }

    bmp
}

fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        if copied <= 0 {
            return String::new();
        }
        OsString::from_wide(&buf[..copied as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn get_process_name_and_path(pid: u32) -> (String, String) {
    if pid == 0 {
        return (String::new(), String::new());
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (String::new(), String::new());
        };
        let mut buf = vec![0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return (String::new(), String::new());
        }
        let full = OsString::from_wide(&buf[..size as usize])
            .to_string_lossy()
            .into_owned();
        let name = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
        (name, full)
    }
}

/// Infers domain from well-known browser tab titles when UI Automation can't read the address bar
/// (e.g. Firefox when accessibility tree is lazy or "(3) Instagram").
pub fn infer_domain_from_title(clean_title: &str) -> Option<(&'static str, Option<&'static str>)> {
    let t = clean_title.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }

    // Social & Entertainment
    if t == "instagram" || t.ends_with("instagram") || t.contains("• instagram") || t.contains("on instagram") {
        return Some(("instagram.com", None));
    }
    if t == "youtube" || t.ends_with(" - youtube") {
        if t.contains("#shorts") || t.contains("shorts") {
            return Some(("youtube.com", Some("/shorts")));
        }
        return Some(("youtube.com", Some("/watch")));
    }
    if t == "tiktok" || t.ends_with(" | tiktok") || t.ends_with(" - tiktok") {
        return Some(("tiktok.com", None));
    }
    if t == "twitch" || t.ends_with(" - twitch") {
        return Some(("twitch.tv", None));
    }
    if t == "netflix" || t.ends_with(" - netflix") {
        return Some(("netflix.com", None));
    }
    if t.ends_with(" / x") || t.ends_with(" on x") || t == "home / x" || t.ends_with(" / twitter") {
        return Some(("x.com", None));
    }
    if t == "facebook" || t.ends_with(" | facebook") || t.ends_with(" - facebook") {
        return Some(("facebook.com", None));
    }
    if t == "reddit" || t.contains(" : r/") || t.ends_with(" - reddit") || t.ends_with(" | reddit") {
        return Some(("reddit.com", None));
    }
    if t.ends_with(" - discord") || t == "discord" {
        return Some(("discord.com", None));
    }
    if t.ends_with(" - spotify") || t == "spotify" {
        return Some(("spotify.com", None));
    }

    // Study / Engineering / Productivity
    if t.ends_with(" · github") || t.ends_with(" - github") || t == "github" {
        return Some(("github.com", None));
    }
    if t.ends_with(" - stack overflow") {
        return Some(("stackoverflow.com", None));
    }
    if t.ends_with(" - wikipedia") {
        return Some(("wikipedia.org", None));
    }
    if t.contains("overleaf") {
        return Some(("overleaf.com", None));
    }
    if t.contains("desmos") {
        return Some(("desmos.com", None));
    }
    if t.contains("wolfram|alpha") || t.contains("wolframalpha") {
        return Some(("wolframalpha.com", None));
    }
    if t.ends_with(" - gradescope") || t == "gradescope" {
        return Some(("gradescope.com", None));
    }
    if t.contains(" - leetcode") || t == "leetcode" {
        return Some(("leetcode.com", None));
    }
    if t == "chatgpt" || t.ends_with(" - chatgpt") {
        return Some(("chatgpt.com", None));
    }
    if t == "claude" || t.ends_with(" - claude") {
        return Some(("claude.ai", None));
    }
    if t.ends_with(" - google docs") {
        return Some(("docs.google.com", None));
    }
    if t.ends_with(" - google sheets") {
        return Some(("sheets.google.com", None));
    }
    if t.ends_with(" - google slides") {
        return Some(("slides.google.com", None));
    }
    if t.ends_with(" - google drive") {
        return Some(("drive.google.com", None));
    }

    None
}

fn get_cursor_pos() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

fn any_mouse_button_used() -> bool {
    unsafe {
        let l = GetAsyncKeyState(VK_LBUTTON.0 as i32);
        let r = GetAsyncKeyState(VK_RBUTTON.0 as i32);
        let m = GetAsyncKeyState(VK_MBUTTON.0 as i32);
        ((l | r | m) as u16 & 0x8001) != 0
    }
}

pub fn get_idle_seconds() -> u64 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii).as_bool() {
            let now = GetTickCount64();
            let now32 = (now & 0xFFFF_FFFF) as u32;
            let diff_ms = now32.wrapping_sub(lii.dwTime) as u64;
            diff_ms / 1000
        } else {
            0
        }
    }
}

pub fn is_browser_process(proc_name: &str) -> bool {
    let p = proc_name.to_lowercase();
    matches!(
        p.as_str(),
        "chrome.exe"
            | "msedge.exe"
            | "firefox.exe"
            | "brave.exe"
            | "opera.exe"
            | "opera_gx.exe"
            | "vivaldi.exe"
            | "arc.exe"
            | "zen.exe"
            | "waterfox.exe"
            | "librewolf.exe"
            | "thorium.exe"
    )
}

fn strip_browser_suffix(title: &str) -> String {
    let suffixes = [
        " - Google Chrome",
        " - Microsoft\u{200b} Edge",
        " - Microsoft Edge",
        " — Mozilla Firefox",
        " - Mozilla Firefox",
        " - Brave",
        " - Opera",
        " - Vivaldi",
        " - Arc",
        " — Zen Browser",
    ];
    let mut s = title.trim();
    for suf in suffixes {
        if let Some(stripped) = s.strip_suffix(suf) {
            s = stripped.trim();
            break;
        }
    }
    // Also remove Edge's " and N more pages - Profile" suffix
    if let Some(idx) = s.find(" and ") {
        if s[idx..].contains("more page") {
            s = s[..idx].trim();
        }
    }
    s.to_string()
}

fn looks_like_url(s: &str) -> bool {
    if s.contains(' ') {
        return false;
    }
    if s.starts_with("http://")
        || s.starts_with("https://")
        || s.starts_with("file://")
        || s.starts_with("localhost")
        || s.starts_with("127.0.0.1")
    {
        return true;
    }
    // Chrome omits https:// in the address bar (e.g. "github.com/rust-lang/rust")
    let host_part = s.split('/').next().unwrap_or("");
    let host_no_port = host_part.split(':').next().unwrap_or("");
    if host_no_port.contains('.') && host_no_port.len() >= 4 {
        let tld = host_no_port.rsplit('.').next().unwrap_or("");
        if tld.len() >= 2 && tld.len() <= 10 && tld.chars().all(|c| c.is_ascii_alphabetic()) {
            return true;
        }
    }
    false
}

fn parse_url_parts(raw: &str) -> (Option<String>, Option<String>, String) {
    let trimmed = raw.trim();
    let normalized = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{}", trimmed)
    };

    let without_scheme = normalized
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);

    let (host_port, path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], Some(without_scheme[idx..].to_string())),
        None => (without_scheme, Some("/".to_string())),
    };

    let host = host_port
        .split('@')
        .last()
        .unwrap_or(host_port)
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase();

    let domain = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let domain_opt = if domain.is_empty() { None } else { Some(domain) };

    (domain_opt, path, normalized)
}

pub fn open_url_in_browser(url: &str) {
    let wide_url: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_op: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(wide_op.as_ptr()),
            PCWSTR(wide_url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub struct ResourceMonitor {
    last_wall: Instant,
    last_proc_100ns: u64,
    num_cpus: f32,
}

impl ResourceMonitor {
    pub fn new() -> Self {
        let num_cpus = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(4.0);
        Self {
            last_wall: Instant::now(),
            last_proc_100ns: current_proc_cpu_100ns(),
            num_cpus,
        }
    }

    pub fn sample(&mut self) -> (f32, f32) {
        let ram_mb = current_ram_mb();
        let now = Instant::now();
        let wall_secs = now.duration_since(self.last_wall).as_secs_f32();
        let cur_cpu = current_proc_cpu_100ns();
        let cpu_pct = if wall_secs > 0.2 {
            let delta_secs = cur_cpu.saturating_sub(self.last_proc_100ns) as f32 * 1e-7;
            self.last_wall = now;
            self.last_proc_100ns = cur_cpu;
            ((delta_secs / wall_secs) / self.num_cpus * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        (ram_mb, (cpu_pct * 100.0).round() / 100.0)
    }
}

fn current_ram_mb() -> f32 {
    unsafe {
        let proc = GetCurrentProcess();
        let mut pmc = PROCESS_MEMORY_COUNTERS::default();
        if GetProcessMemoryInfo(
            proc,
            &mut pmc,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .is_ok()
        {
            let mb = pmc.WorkingSetSize as f32 / (1024.0 * 1024.0);
            (mb * 10.0).round() / 10.0
        } else {
            0.0
        }
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn current_proc_cpu_100ns() -> u64 {
    unsafe {
        let proc = GetCurrentProcess();
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetProcessTimes(proc, &mut creation, &mut exit, &mut kernel, &mut user).is_ok() {
            filetime_to_u64(kernel) + filetime_to_u64(user)
        } else {
            0
        }
    }
}
