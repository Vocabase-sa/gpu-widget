use std::{env, fs, path::PathBuf};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_F1,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Layer {
    Front,
    Back,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Backdrop {
    Acrylic,
    Solid,
}

#[derive(Clone)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: VIRTUAL_KEY,
    pub label: String,
}

#[derive(Clone)]
pub struct Config {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub layer: Layer,
    pub hotkey: Option<Hotkey>,
    pub adapter: String,
    pub backdrop: Backdrop,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            layer: Layer::Front,
            hotkey: parse_hotkey("Ctrl+Alt+Shift+G"),
            adapter: "NVIDIA".into(),
            backdrop: Backdrop::Acrylic,
        }
    }
}

pub fn file_path() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("gpu-widget.ini")))
        .unwrap_or_else(|| PathBuf::from("gpu-widget.ini"))
}

pub fn load() -> Config {
    let mut result = Config::default();
    let Ok(text) = fs::read_to_string(file_path()) else {
        return result;
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "x" => result.x = value.parse().ok(),
            "y" => result.y = value.parse().ok(),
            "layer" => match value.to_ascii_lowercase().as_str() {
                "front" => result.layer = Layer::Front,
                "back" => result.layer = Layer::Back,
                _ => {}
            },
            "hotkey" => {
                result.hotkey = if value.is_empty() || value.eq_ignore_ascii_case("none") {
                    None
                } else {
                    parse_hotkey(value)
                }
            }
            "adapter" => result.adapter = value.to_string(),
            "backdrop" => match value.to_ascii_lowercase().as_str() {
                "acrylic" => result.backdrop = Backdrop::Acrylic,
                "solid" => result.backdrop = Backdrop::Solid,
                _ => {}
            },
            _ => {}
        }
    }
    result
}

pub fn save(config: &Config) -> std::io::Result<()> {
    let x = config.x.map_or_else(|| "".into(), |v| v.to_string());
    let y = config.y.map_or_else(|| "".into(), |v| v.to_string());
    let hotkey = config.hotkey.as_ref().map_or("none", |h| h.label.as_str());
    let layer = if config.layer == Layer::Front {
        "front"
    } else {
        "back"
    };
    let backdrop = if config.backdrop == Backdrop::Acrylic {
        "acrylic"
    } else {
        "solid"
    };
    let text = format!("; GPU Widget configuration\nx={x}\ny={y}\nlayer={layer}\nhotkey={hotkey}\nadapter={}\nbackdrop={backdrop}\n", config.adapter);
    let target = file_path();
    let temporary = target.with_extension("ini.tmp");
    fs::write(&temporary, text)?;
    fs::rename(temporary, target)
}

pub fn parse_hotkey(text: &str) -> Option<Hotkey> {
    let mut mods = 0;
    let mut key = None;
    for token in text.split('+').map(str::trim).filter(|x| !x.is_empty()) {
        let lower = token.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "alt" => mods |= MOD_ALT.0,
            "shift" => mods |= MOD_SHIFT.0,
            "win" => mods |= MOD_WIN.0,
            _ if lower.len() == 1 && lower.as_bytes()[0].is_ascii_alphanumeric() => {
                key = Some(lower.as_bytes()[0].to_ascii_uppercase() as u16)
            }
            _ if lower.starts_with('f') => {
                if let Ok(n) = lower[1..].parse::<u16>() {
                    if (1..=24).contains(&n) {
                        key = Some(VK_F1.0 + n - 1);
                    }
                }
            }
            _ => return None,
        }
    }
    let vk = VIRTUAL_KEY(key?);
    if mods == 0 {
        return None;
    }
    let mut parts: Vec<String> = [
        (MOD_CONTROL.0, "Ctrl"),
        (MOD_ALT.0, "Alt"),
        (MOD_SHIFT.0, "Shift"),
        (MOD_WIN.0, "Win"),
    ]
    .iter()
    .filter(|(flag, _)| mods & flag != 0)
    .map(|(_, label)| label.to_string())
    .collect();
    parts.push(if (0x70..=0x87).contains(&vk.0) {
        format!("F{}", vk.0 - 0x6f)
    } else {
        (vk.0 as u8 as char).to_string()
    });
    Some(Hotkey {
        mods,
        vk,
        label: parts.join("+"),
    })
}
