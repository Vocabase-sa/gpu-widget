//! Thème Windows (clair / sombre, transparence), attributs DWM et palette de la maquette.

use std::{ffi::c_void, mem::size_of};

use windows::{
    core::{w, PCSTR, PCWSTR},
    Win32::{
        Foundation::{BOOL, HWND},
        Graphics::{
            Direct2D::Common::D2D1_COLOR_F,
            Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE},
        },
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
        },
        UI::Controls::MARGINS,
    },
};

// Attributs DWM utilisés (valeurs numériques du SDK Windows 11)
const ATTR_DARK_MODE: i32 = 20;
const ATTR_CORNERS: i32 = 33;
const ATTR_BORDER_COLOR: i32 = 34;
const ATTR_BACKDROP: i32 = 38;
const CORNERS_ROUND: u32 = 2;
const BACKDROP_NONE: u32 = 1;
const BACKDROP_ACRYLIC: u32 = 3;

/// Couleurs de la maquette (alpha non prémultiplié).
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: D2D1_COLOR_F,
    pub hover: D2D1_COLOR_F,
    pub spark_bg: D2D1_COLOR_F,
    pub spark_border: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_tertiary: D2D1_COLOR_F,
    pub graph_stroke: D2D1_COLOR_F,
    pub graph_grid: D2D1_COLOR_F,
    pub warning: D2D1_COLOR_F,
    pub critical: D2D1_COLOR_F,
    pub button_hover: D2D1_COLOR_F,
    pub button_pressed: D2D1_COLOR_F,
}

/// Couleur depuis un hex 0xRRGGBB et une opacité.
const fn rgb(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

const DARK: Palette = Palette {
    bg: rgb(0x202020, 1.0),
    hover: rgb(0xFFFFFF, 0.04),
    spark_bg: rgb(0x000000, 0.22),
    spark_border: rgb(0xFFFFFF, 0.08),
    text_primary: rgb(0xFFFFFF, 1.0),
    text_secondary: rgb(0xFFFFFF, 0.72),
    text_tertiary: rgb(0xFFFFFF, 0.45),
    graph_stroke: rgb(0xB170FF, 1.0),
    graph_grid: rgb(0xFFFFFF, 0.07),
    warning: rgb(0xFFB900, 1.0),
    critical: rgb(0xFF7A85, 1.0),
    button_hover: rgb(0xFFFFFF, 0.09),
    button_pressed: rgb(0xFFFFFF, 0.05),
};

const LIGHT: Palette = Palette {
    bg: rgb(0xF3F3F3, 1.0),
    hover: rgb(0x000000, 0.03),
    spark_bg: rgb(0x000000, 0.045),
    spark_border: rgb(0x000000, 0.08),
    text_primary: rgb(0x000000, 0.90),
    text_secondary: rgb(0x000000, 0.62),
    text_tertiary: rgb(0x000000, 0.42),
    graph_stroke: rgb(0x7B38C2, 1.0),
    graph_grid: rgb(0x000000, 0.07),
    warning: rgb(0x9D5D00, 1.0),
    critical: rgb(0xC42B1C, 1.0),
    button_hover: rgb(0x000000, 0.06),
    button_pressed: rgb(0x000000, 0.035),
};

pub fn palette(dark: bool) -> Palette {
    if dark {
        DARK
    } else {
        LIGHT
    }
}

/// Lit le réglage « mode des applications » et la transparence Windows : (sombre, transparence).
pub fn read_settings() -> (bool, bool) {
    let personalize = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let light = read_dword(personalize, w!("AppsUseLightTheme")).unwrap_or(1) != 0;
    let transparency = read_dword(personalize, w!("EnableTransparency")).unwrap_or(1) != 0;
    (!light, transparency)
}

fn read_dword(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: tampon de 4 octets valide pour un REG_DWORD, taille transmise.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

/// Applique coins arrondis, bordure, mode sombre et fond (acrylique ou opaque).
/// Retourne `true` si l'acrylique est effectivement actif.
pub fn apply(hwnd: HWND, want_acrylic: bool, dark: bool) -> bool {
    let border: u32 = if dark { 0x0038_3838 } else { 0x00D4_D4D4 };
    set_menu_theme(dark);
    set_attr(hwnd, ATTR_DARK_MODE, &BOOL::from(dark));
    set_attr(hwnd, ATTR_CORNERS, &CORNERS_ROUND);
    set_attr(hwnd, ATTR_BORDER_COLOR, &border);
    let acrylic = want_acrylic && set_attr(hwnd, ATTR_BACKDROP, &BACKDROP_ACRYLIC);
    if !acrylic {
        set_attr(hwnd, ATTR_BACKDROP, &BACKDROP_NONE);
    }
    // L'acrylique n'est visible que si le cadre DWM couvre toute la zone client.
    let m = if acrylic { -1 } else { 0 };
    let margins = MARGINS {
        cxLeftWidth: m,
        cxRightWidth: m,
        cyTopHeight: m,
        cyBottomHeight: m,
    };
    // SAFETY: fenêtre valide, structure MARGINS locale.
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
    acrylic
}

/// Menus contextuels clairs ou sombres comme Windows. Seule voie connue : les fonctions
/// non documentées d'uxtheme.dll (ordinal 135 SetPreferredAppMode, 136 FlushMenuThemes,
/// Windows 10 1903+), utilisées par de nombreuses applications. Absentes : menu clair.
fn set_menu_theme(dark: bool) {
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    // SAFETY: signatures connues de ces ordinaux ; appel ignoré s'ils sont introuvables.
    unsafe {
        let Ok(uxtheme) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        if let Some(f) = GetProcAddress(uxtheme, PCSTR(135 as *const u8)) {
            let set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_preferred_app_mode(if dark { FORCE_DARK } else { FORCE_LIGHT });
        }
        if let Some(f) = GetProcAddress(uxtheme, PCSTR(136 as *const u8)) {
            let flush_menu_themes: unsafe extern "system" fn() = std::mem::transmute(f);
            flush_menu_themes();
        }
    }
}

fn set_attr<T>(hwnd: HWND, attr: i32, value: &T) -> bool {
    // SAFETY: pointeur et taille d'une valeur locale de type T.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(attr),
            value as *const T as *const c_void,
            size_of::<T>() as u32,
        )
        .is_ok()
    }
}
