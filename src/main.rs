#![windows_subsystem = "windows"]
//! GPU Widget : tuile Windows 11 affichant l'utilisation (mêmes chiffres que le
//! Gestionnaire des tâches) et la température du GPU, au premier plan ou collée au bureau.

mod autostart;
mod config;
mod gpu;
mod render;
mod theme;

use std::{collections::VecDeque, io::Write, mem::size_of};

use config::{Backdrop, Config, Layer};
use render::{Renderer, TempAlert, View};
use windows::{
    core::{w, Error, Result, PCWSTR},
    Win32::{
        Foundation::{
            GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
        },
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint,
            MonitorFromRect, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONULL,
            MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            HiDpi::{
                GetDpiForWindow, SetProcessDpiAwarenessContext,
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            },
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{
                RegisterHotKey, ReleaseCapture, SetCapture, TrackMouseEvent, UnregisterHotKey,
                HOT_KEY_MODIFIERS, MOD_NOREPEAT, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
            },
            WindowsAndMessaging::*,
        },
    },
};

const WIDTH_DIP: f32 = render::TILE_WIDTH;
const HEIGHT_DIP: f32 = render::TILE_HEIGHT;
const MARGIN_DIP: f32 = 16.0;
const HISTORY_LEN: usize = 60;
const TIMER_SAMPLE: usize = 1;
const TIMER_FIRST: usize = 2;
const HOTKEY_ID: i32 = 1;
const CMD_FRONT: usize = 1;
const CMD_BACK: usize = 2;
const CMD_TOGGLE: usize = 3;
const CMD_AUTOSTART: usize = 4;
const CMD_QUIT: usize = 5;

struct State {
    cfg: Config,
    gpu: gpu::Gpu,
    renderer: Renderer,
    history: VecDeque<Option<f32>>,
    last: gpu::Sample,
    alert: TempAlert,
    hotkey_ok: bool,
    hovering: bool,
    pin_hot: bool,
    pin_pressed: bool,
    dark: bool,
    acrylic: bool,
}

fn main() {
    std::panic::set_hook(Box::new(|info| log_line(&format!("panique : {info}"))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--autostart") {
        let ok = match args.get(1).map(String::as_str) {
            Some("on") => autostart::enable().is_ok(),
            Some("off") => autostart::disable().is_ok(),
            _ => false,
        };
        std::process::exit(if ok { 0 } else { 1 });
    }
    // SAFETY: appels Win32 sur le thread principal, propriétaire de la fenêtre.
    if let Err(e) = unsafe { run() } {
        log_line(&format!("erreur fatale : {e}"));
    }
}

/// Journal d'erreurs à côté de l'exe (pas de console en mode fenêtré).
fn log_line(message: &str) {
    let Ok(mut path) = std::env::current_exe() else {
        return;
    };
    path.set_file_name("gpu-widget.log");
    // Au-delà de 1 Mo, l'ancien journal devient gpu-widget.log.old.
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_048_576) {
        let _ = std::fs::rename(&path, path.with_extension("log.old"));
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "[{seconds}] {message}");
    }
}

unsafe fn run() -> Result<()> {
    // Instance unique : un second lancement s'arrête sans rien faire.
    let _mutex = CreateMutexW(None, true, w!("Local\\VocabaseGpuWidget"))?;
    if GetLastError() == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

    let cfg = config::load();
    let instance = GetModuleHandleW(None)?;
    let class = w!("VocabaseGpuWidget");
    let wc = WNDCLASSW {
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hInstance: instance.into(),
        lpfnWndProc: Some(wndproc),
        lpszClassName: class,
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err(Error::from_win32());
    }
    let mut ex_style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    if cfg.layer == Layer::Front {
        ex_style |= WS_EX_TOPMOST;
    }
    let hwnd = CreateWindowExW(
        ex_style,
        class,
        w!("GPU Widget"),
        WS_POPUP,
        cfg.x.unwrap_or(0),
        cfg.y.unwrap_or(0),
        WIDTH_DIP as i32,
        HEIGHT_DIP as i32,
        None,
        None,
        instance,
        None,
    )?;

    let (dark, transparency) = theme::read_settings();
    let acrylic = theme::apply(hwnd, cfg.backdrop == Backdrop::Acrylic && transparency, dark);
    let layer = cfg.layer;
    let hotkey = cfg.hotkey.clone();
    let state = Box::new(State {
        gpu: gpu::Gpu::new(&cfg.adapter),
        renderer: Renderer::new()?,
        history: VecDeque::from(vec![None; HISTORY_LEN]),
        last: gpu::Sample::default(),
        alert: TempAlert::Normal,
        hotkey_ok: false,
        hovering: false,
        pin_hot: false,
        pin_pressed: false,
        dark,
        acrylic,
        cfg,
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);

    place_window(hwnd);
    apply_z_order(hwnd, layer);
    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    // Premier relevé rapide, puis toutes les secondes.
    SetTimer(hwnd, TIMER_FIRST, 300, None);
    SetTimer(hwnd, TIMER_SAMPLE, 1000, None);
    if let Some(h) = hotkey {
        let ok = RegisterHotKey(hwnd, HOTKEY_ID, HOT_KEY_MODIFIERS(h.mods) | MOD_NOREPEAT, h.vk.0 as u32).is_ok();
        if !ok {
            log_line(&format!(
                "raccourci {} indisponible (déjà utilisé ailleurs) : changer « hotkey » dans gpu-widget.ini",
                h.label
            ));
        }
        if let Some(s) = state_of(hwnd) {
            s.hotkey_ok = ok;
        }
    }

    let mut message = MSG::default();
    while GetMessageW(&mut message, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    Ok(())
}

/// État de la fenêtre. Ne jamais garder la référence pendant un appel Win32 qui peut
/// renvoyer un message à la fenêtre (SetWindowPos, TrackPopupMenuEx, DestroyWindow...).
unsafe fn state_of<'a>(hwnd: HWND) -> Option<&'a mut State> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State).as_mut()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // L'épingle est un bouton (zone client) ; le reste de la tuile se comporte
        // comme une barre de titre : déplacement natif.
        WM_NCHITTEST => {
            let point = POINT {
                x: lparam.0 as i16 as i32,
                y: (lparam.0 >> 16) as i16 as i32,
            };
            let hit = if on_pin(hwnd, point) { HTCLIENT } else { HTCAPTION };
            return LRESULT(hit as isize);
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                SetCursor(hand);
            }
            return LRESULT(1);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        _ => {}
    }
    if state_of(hwnd).is_none() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_NCLBUTTONDBLCLK => toggle_layer(hwnd),
        WM_CONTEXTMENU => {
            let (x, y) = if lparam.0 == -1 {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                (p.x, p.y)
            } else {
                (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32)
            };
            show_menu(hwnd, x, y);
        }
        WM_MOUSEMOVE | WM_NCMOUSEMOVE | WM_MOUSELEAVE | WM_NCMOUSELEAVE => update_hover(hwnd),
        WM_LBUTTONDOWN => press_pin(hwnd),
        WM_LBUTTONUP => release_pin(hwnd, lparam),
        WM_CAPTURECHANGED => {
            if let Some(s) = state_of(hwnd) {
                if std::mem::take(&mut s.pin_pressed) {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
        WM_WINDOWPOSCHANGING => {
            keep_at_bottom(hwnd, lparam);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_EXITSIZEMOVE => save_position(hwnd),
        WM_TIMER => on_timer(hwnd, wparam.0),
        WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => toggle_layer(hwnd),
        WM_PAINT => paint(hwnd),
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = *(lparam.0 as *const RECT);
            let (w, h) = window_size(dpi);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, None, suggested.left, suggested.top, w, h, flags);
        }
        WM_SETTINGCHANGE => {
            if is_theme_change(lparam) {
                refresh_theme(hwnd);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        WM_DISPLAYCHANGE => ensure_visible(hwnd),
        WM_ENDSESSION if wparam.0 != 0 => save_position(hwnd),
        WM_DESTROY => on_destroy(hwnd),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe fn on_timer(hwnd: HWND, id: usize) {
    if id == TIMER_FIRST {
        let _ = KillTimer(hwnd, TIMER_FIRST);
    } else if id != TIMER_SAMPLE {
        return;
    }
    if let Some(s) = state_of(hwnd) {
        let sample = s.gpu.sample();
        s.history.pop_front();
        s.history.push_back(sample.util);
        s.alert = s.alert.next(sample.temp);
        s.last = sample;
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    BeginPaint(hwnd, &mut ps);
    let dpi = GetDpiForWindow(hwnd);
    if let Some(s) = state_of(hwnd) {
        let view = View {
            name: &s.gpu.name,
            history: &s.history,
            sample: s.last,
            alert: s.alert,
            front: s.cfg.layer == Layer::Front,
            hovering: s.hovering,
            pin_hot: s.pin_hot,
            pin_pressed: s.pin_pressed,
            acrylic: s.acrylic,
            dark: s.dark,
        };
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        if let Err(e) = s.renderer.paint(ps.hdc, &rect, dpi, &view) {
            log_line(&format!("rendu : {e}"));
        }
    }
    let _ = EndPaint(hwnd, &ps);
}

/// Point écran sur le bouton épingle ?
unsafe fn on_pin(hwnd: HWND, screen: POINT) -> bool {
    let mut p = screen;
    let _ = ScreenToClient(hwnd, &mut p);
    client_on_pin(hwnd, p.x, p.y)
}

/// Point client (pixels) sur le bouton épingle ?
unsafe fn client_on_pin(hwnd: HWND, x: i32, y: i32) -> bool {
    let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
    render::pin_hit(x as f32 / scale, y as f32 / scale)
}

/// Survol de la tuile et de l'épingle, recalculé depuis la position réelle du curseur :
/// les messages de sortie arrivent aussi quand on passe de la tuile à l'épingle.
unsafe fn update_hover(hwnd: HWND) {
    let mut cursor = POINT::default();
    let _ = GetCursorPos(&mut cursor);
    let inside = WindowFromPoint(cursor) == hwnd;
    let pin_hot = inside && on_pin(hwnd, cursor);
    if inside {
        // Message de sortie pour la zone survolée : client (épingle) ou non-client (reste).
        let mut track = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: if pin_hot { TME_LEAVE } else { TME_LEAVE | TME_NONCLIENT },
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        let _ = TrackMouseEvent(&mut track);
    }
    let Some(s) = state_of(hwnd) else { return };
    if s.hovering != inside || s.pin_hot != pin_hot {
        s.hovering = inside;
        s.pin_hot = pin_hot;
        let _ = InvalidateRect(hwnd, None, false);
    }
}

/// Bouton gauche enfoncé sur l'épingle (seule zone client) : capture jusqu'au relâchement.
unsafe fn press_pin(hwnd: HWND) {
    if let Some(s) = state_of(hwnd) {
        s.pin_pressed = true;
    }
    SetCapture(hwnd);
    let _ = InvalidateRect(hwnd, None, false);
}

/// Relâché sur l'épingle : bascule premier plan / arrière-plan, comme un vrai bouton.
unsafe fn release_pin(hwnd: HWND, lparam: LPARAM) {
    let pressed = state_of(hwnd).is_some_and(|s| std::mem::take(&mut s.pin_pressed));
    let _ = ReleaseCapture();
    let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    if pressed && client_on_pin(hwnd, x, y) {
        toggle_layer(hwnd);
    }
    update_hover(hwnd);
    let _ = InvalidateRect(hwnd, None, false);
}

/// En arrière-plan, toute remontée dans l'ordre Z est redirigée vers le bas de la pile.
unsafe fn keep_at_bottom(hwnd: HWND, lparam: LPARAM) {
    let back = state_of(hwnd).is_some_and(|s| s.cfg.layer == Layer::Back);
    let pos = &mut *(lparam.0 as *mut WINDOWPOS);
    if back && pos.flags.0 & SWP_NOZORDER.0 == 0 {
        pos.hwndInsertAfter = HWND_BOTTOM;
    }
}

unsafe fn apply_z_order(hwnd: HWND, layer: Layer) {
    // HWND_BOTTOM retire aussi l'attribut « topmost ».
    let after = match layer {
        Layer::Front => HWND_TOPMOST,
        Layer::Back => HWND_BOTTOM,
    };
    let _ = SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

unsafe fn set_layer(hwnd: HWND, layer: Layer) {
    if let Some(s) = state_of(hwnd) {
        s.cfg.layer = layer;
        let _ = config::save(&s.cfg);
    }
    apply_z_order(hwnd, layer);
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn toggle_layer(hwnd: HWND) {
    if let Some(layer) = state_of(hwnd).map(|s| s.cfg.layer) {
        set_layer(hwnd, match layer {
            Layer::Front => Layer::Back,
            Layer::Back => Layer::Front,
        });
    }
}

unsafe fn show_menu(hwnd: HWND, x: i32, y: i32) {
    let Some((layer, toggle_label)) = state_of(hwnd).map(|s| {
        let shortcut = match (&s.cfg.hotkey, s.hotkey_ok) {
            (Some(h), true) => h.label.clone(),
            _ => "double-clic".to_string(),
        };
        (s.cfg.layer, format!("Basculer\t{shortcut}"))
    }) else {
        return;
    };
    let autostart_on = autostart::is_enabled();
    let Ok(menu) = CreatePopupMenu() else { return };
    let toggle: Vec<u16> = toggle_label.encode_utf16().chain([0]).collect();
    let autostart_flags = if autostart_on { MF_STRING | MF_CHECKED } else { MF_STRING };
    let _ = AppendMenuW(menu, MF_STRING, CMD_FRONT, w!("Premier plan"));
    let _ = AppendMenuW(menu, MF_STRING, CMD_BACK, w!("Arrière-plan"));
    let current = if layer == Layer::Front { CMD_FRONT } else { CMD_BACK };
    let _ = CheckMenuRadioItem(menu, CMD_FRONT as u32, CMD_BACK as u32, current as u32, MF_BYCOMMAND.0);
    let _ = AppendMenuW(menu, MF_STRING, CMD_TOGGLE, PCWSTR(toggle.as_ptr()));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, autostart_flags, CMD_AUTOSTART, w!("Lancer au démarrage de Windows"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quitter"));

    // Indispensable pour que le menu se ferme en cliquant ailleurs.
    let _ = SetForegroundWindow(hwnd);
    let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY;
    let command = TrackPopupMenuEx(menu, flags.0, x, y, hwnd, None).0 as usize;
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));

    match command {
        CMD_FRONT => set_layer(hwnd, Layer::Front),
        CMD_BACK => set_layer(hwnd, Layer::Back),
        CMD_TOGGLE => toggle_layer(hwnd),
        CMD_AUTOSTART => {
            let result = if autostart_on { autostart::disable() } else { autostart::enable() };
            if let Err(e) = result {
                log_line(&format!("démarrage automatique : {e}"));
            }
        }
        CMD_QUIT => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

fn window_size(dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    ((WIDTH_DIP * scale).round() as i32, (HEIGHT_DIP * scale).round() as i32)
}

/// Coin supérieur droit de la zone de travail de l'écran principal.
unsafe fn default_position(w: i32, dpi: u32) -> (i32, i32) {
    let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = GetMonitorInfoW(monitor, &mut info);
    let margin = (MARGIN_DIP * dpi as f32 / 96.0).round() as i32;
    (info.rcWork.right - w - margin, info.rcWork.top + margin)
}

unsafe fn on_screen(x: i32, y: i32, w: i32, h: i32) -> bool {
    let rect = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid()
}

/// Position mémorisée si elle est encore sur un écran, sinon position par défaut.
unsafe fn place_window(hwnd: HWND) {
    let dpi = GetDpiForWindow(hwnd);
    let (w, h) = window_size(dpi);
    let saved = state_of(hwnd).and_then(|s| s.cfg.x.zip(s.cfg.y));
    let (x, y) = match saved {
        Some((x, y)) if on_screen(x, y, w, h) => (x, y),
        _ => default_position(w, dpi),
    };
    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

unsafe fn ensure_visible(hwnd: HWND) {
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_ok()
        && !on_screen(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top)
    {
        if let Some(s) = state_of(hwnd) {
            s.cfg.x = None;
            s.cfg.y = None;
        }
        place_window(hwnd);
        save_position(hwnd);
    }
}

unsafe fn save_position(hwnd: HWND) {
    let mut rect = RECT::default();
    if GetWindowRect(hwnd, &mut rect).is_err() {
        return;
    }
    if let Some(s) = state_of(hwnd) {
        s.cfg.x = Some(rect.left);
        s.cfg.y = Some(rect.top);
        if let Err(e) = config::save(&s.cfg) {
            log_line(&format!("sauvegarde de la configuration : {e}"));
        }
    }
}

unsafe fn is_theme_change(lparam: LPARAM) -> bool {
    lparam.0 != 0
        && PCWSTR(lparam.0 as *const u16)
            .to_string()
            .is_ok_and(|s| s == "ImmersiveColorSet")
}

unsafe fn refresh_theme(hwnd: HWND) {
    let Some(want_acrylic) = state_of(hwnd).map(|s| s.cfg.backdrop == Backdrop::Acrylic) else {
        return;
    };
    let (dark, transparency) = theme::read_settings();
    let acrylic = theme::apply(hwnd, want_acrylic && transparency, dark);
    if let Some(s) = state_of(hwnd) {
        s.dark = dark;
        s.acrylic = acrylic;
    }
    let _ = InvalidateRect(hwnd, None, false);
}

unsafe fn on_destroy(hwnd: HWND) {
    save_position(hwnd);
    let _ = KillTimer(hwnd, TIMER_SAMPLE);
    let _ = KillTimer(hwnd, TIMER_FIRST);
    let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut State;
    if !ptr.is_null() {
        let state = Box::from_raw(ptr);
        if state.hotkey_ok {
            let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
        }
    }
    PostQuitMessage(0);
}
