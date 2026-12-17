//! Rendu Direct2D / DirectWrite de la tuile (maquette conçue avec Gemini).
//! Toutes les coordonnées sont en DIP : la cible de rendu est réglée sur le DPI de la fenêtre.

use std::collections::VecDeque;

use windows::{
    core::{w, Result, HSTRING},
    Win32::{
        Foundation::{BOOL, D2DERR_RECREATE_TARGET, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
    },
};

use crate::{gpu::Sample, theme::Palette};

// Géométrie de la maquette (DIP)
const SPARK: D2D_RECT_F = D2D_RECT_F {
    left: 10.0,
    top: 10.0,
    right: 74.0,
    bottom: 54.0,
};
const PLOT_TOP: f32 = 11.0;
const PLOT_BOTTOM: f32 = 53.0;
const GRID_Y: f32 = 32.0;
const FLAT_Y: f32 = 52.25;
const TEXT_LEFT: f32 = 84.0;
const TEXT_RIGHT: f32 = 200.0;
const LINE1_BASELINE: f32 = 20.5;
const LINE2_BASELINE: f32 = 52.0;
/// Taille de la tuile (DIP).
pub const TILE_WIDTH: f32 = 210.0;
pub const TILE_HEIGHT: f32 = 64.0;
/// Bouton épingle : fond dessiné au survol, centré sur l'ancienne position de l'icône.
const PIN_BUTTON: D2D_RECT_F = D2D_RECT_F {
    left: 183.0,
    top: 5.0,
    right: 205.0,
    bottom: 27.0,
};
/// Zone de clic de l'épingle, plus large que le bouton : tout le coin supérieur droit.
const PIN_HIT_LEFT: f32 = 176.0;
const PIN_HIT_BOTTOM: f32 = 32.0;
const PIN_PINNED: &str = "\u{E841}"; // PinnedFill : au premier plan
const PIN_UNPINNED: &str = "\u{E718}"; // Pin : en arrière-plan
const NNBSP: char = '\u{202F}';

/// Le point (coordonnées client en DIP) est-il sur le bouton épingle ?
pub fn pin_hit(x: f32, y: f32) -> bool {
    (PIN_HIT_LEFT..=TILE_WIDTH).contains(&x) && (0.0..=PIN_HIT_BOTTOM).contains(&y)
}

/// Niveau d'alerte de température (seuils RTX 4090, hystérésis de 2 °C à la descente).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TempAlert {
    Normal,
    Warning,
    Critical,
}

impl TempAlert {
    pub fn next(self, temp: Option<u32>) -> Self {
        use TempAlert::*;
        let Some(t) = temp else { return Normal };
        match self {
            Normal if t >= 83 => Critical,
            Normal if t >= 75 => Warning,
            Normal => Normal,
            Warning if t >= 83 => Critical,
            Warning if t <= 73 => Normal,
            Warning => Warning,
            Critical if t <= 73 => Normal,
            Critical if t <= 81 => Warning,
            Critical => Critical,
        }
    }
}

/// Ce qu'il faut dessiner.
pub struct View<'a> {
    pub name: &'a str,
    pub history: &'a VecDeque<Option<f32>>,
    pub sample: Sample,
    pub alert: TempAlert,
    pub front: bool,
    pub hovering: bool,
    /// Souris sur l'épingle, et bouton gauche enfoncé dessus.
    pub pin_hot: bool,
    pub pin_pressed: bool,
    pub acrylic: bool,
    pub dark: bool,
}

struct Fonts {
    title: IDWriteTextFormat,
    name: IDWriteTextFormat,
    value: IDWriteTextFormat,
    temp: IDWriteTextFormat,
    temp_bold: IDWriteTextFormat,
    icon: Option<IDWriteTextFormat>,
}

pub struct Renderer {
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    target: Option<ID2D1DCRenderTarget>,
    fonts: Fonts,
    tabular: IDWriteTypography,
    round: ID2D1StrokeStyle,
    grid_dash: ID2D1StrokeStyle,
    idle_dash: ID2D1StrokeStyle,
}

#[derive(Clone, Copy)]
enum Align {
    Leading,
    Trailing,
}

impl Renderer {
    pub fn new() -> Result<Self> {
        // SAFETY: création de fabriques COM sans état partagé.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let fonts_found = system_fonts(&write);
            let pick = |names: &[&str]| family(fonts_found.as_ref(), names);
            let segoe = || HSTRING::from("Segoe UI");
            let text = pick(&["Segoe UI Variable Text"]).unwrap_or_else(segoe);
            let small = pick(&["Segoe UI Variable Small"]).unwrap_or_else(segoe);
            let display = pick(&["Segoe UI Variable Display"]).unwrap_or_else(segoe);
            let icons = pick(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]);

            let name = text_format(&write, &small, DWRITE_FONT_WEIGHT_NORMAL, 11.5)?;
            let ellipsis = write.CreateEllipsisTrimmingSign(&name)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            name.SetTrimming(&trimming, &ellipsis)?;

            let fonts = Fonts {
                title: text_format(&write, &text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.0)?,
                name,
                value: text_format(&write, &display, DWRITE_FONT_WEIGHT_SEMI_BOLD, 22.0)?,
                temp: text_format(&write, &text, DWRITE_FONT_WEIGHT_MEDIUM, 12.5)?,
                temp_bold: text_format(&write, &text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 12.5)?,
                icon: match icons {
                    Some(f) => Some(text_format(&write, &f, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?),
                    None => None,
                },
            };

            // Chiffres tabulaires : la valeur ne « tressaute » pas d'une seconde à l'autre.
            let tabular = write.CreateTypography()?;
            tabular.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;

            // Les tirets personnalisés D2D s'expriment en multiples de l'épaisseur du trait.
            let round = stroke(&d2d, D2D1_CAP_STYLE_ROUND, None)?;
            let grid_dash = stroke(&d2d, D2D1_CAP_STYLE_FLAT, Some(&[2.0 / 0.75, 2.0 / 0.75]))?;
            let idle_dash = stroke(&d2d, D2D1_CAP_STYLE_FLAT, Some(&[2.0, 2.0]))?;

            Ok(Self {
                d2d,
                write,
                target: None,
                fonts,
                tabular,
                round,
                grid_dash,
                idle_dash,
            })
        }
    }

    /// Dessine la tuile dans le contexte GDI de WM_PAINT (`hdc`, zone `rect` en pixels).
    /// Une cible liée au DC ne saute jamais l'affichage, contrairement à une cible HWND
    /// qui s'interrompt quand elle croit la fenêtre occultée (fréquent en arrière-plan).
    pub fn paint(&mut self, hdc: HDC, rect: &RECT, dpi: u32, view: &View) -> Result<()> {
        let target = self.target()?;
        // SAFETY: DC valide pendant WM_PAINT ; dessin encadré par BeginDraw / EndDraw.
        unsafe {
            target.SetDpi(dpi as f32, dpi as f32);
            target.BindDC(hdc, rect)?;
            target.BeginDraw();
            // Pas de ClearType sur un fond transparent (acrylique).
            target.SetTextAntialiasMode(if view.acrylic {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE
            });
            let drawn = self.draw(&target, view);
            let ended = target.EndDraw(None, None);
            if let Err(e) = &ended {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                }
            }
            drawn.and(ended)
        }
    }

    fn target(&mut self) -> Result<ID2D1DCRenderTarget> {
        if let Some(target) = &self.target {
            return Ok(target.clone());
        }
        // Rendu logiciel : trivial pour 210 x 64 DIP, n'occupe pas le GPU mesuré
        // et évite de charger le pilote graphique en mémoire.
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            ..Default::default()
        };
        // SAFETY: propriétés locales.
        let target = unsafe { self.d2d.CreateDCRenderTarget(&props)? };
        self.target = Some(target.clone());
        Ok(target)
    }

    unsafe fn draw(&self, rt: &ID2D1RenderTarget, v: &View) -> Result<()> {
        let p = crate::theme::palette(v.dark);
        let brush = rt.CreateSolidColorBrush(&p.text_primary, None)?;
        let size = rt.GetSize();
        let full = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: size.width,
            bottom: size.height,
        };

        // Fond : teinte sur l'acrylique système, sinon couleur opaque de repli.
        if v.acrylic {
            rt.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));
            let tint = match (v.front, v.dark) {
                (true, true) => 0.55,
                (true, false) => 0.62,
                (false, true) => 0.42,
                (false, false) => 0.50,
            };
            brush.SetColor(&with_alpha(p.bg, tint));
            rt.FillRectangle(&full, &brush);
        } else {
            rt.Clear(Some(&p.bg));
        }
        if v.hovering {
            brush.SetColor(&p.hover);
            rt.FillRectangle(&full, &brush);
        }

        // En arrière-plan, le contenu s'efface un peu pour se fondre dans le bureau.
        let k = match (v.front || v.hovering, v.dark) {
            (true, _) => 1.0,
            (false, true) => 0.78,
            (false, false) => 0.82,
        };
        let unavailable = v.sample.util.is_none();
        self.draw_sparkline(rt, &brush, v, &p, k, unavailable)?;
        self.draw_texts(rt, &brush, v, &p, k, unavailable)
    }

    unsafe fn draw_sparkline(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        v: &View,
        p: &Palette,
        k: f32,
        unavailable: bool,
    ) -> Result<()> {
        let container = D2D1_ROUNDED_RECT {
            rect: SPARK,
            radiusX: 4.0,
            radiusY: 4.0,
        };
        brush.SetColor(&fade(p.spark_bg, k));
        rt.FillRoundedRectangle(&container, brush);

        rt.PushAxisAlignedClip(&SPARK, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let left = point(SPARK.left, GRID_Y);
        let right = point(SPARK.right, GRID_Y);
        if unavailable {
            brush.SetColor(&fade(p.text_tertiary, k * 0.30));
            rt.DrawLine(left, right, brush, 1.0, &self.idle_dash);
        } else {
            brush.SetColor(&fade(p.graph_grid, k));
            rt.DrawLine(left, right, brush, 0.75, &self.grid_dash);
            if v.history.iter().all(|x| x.unwrap_or(0.0) <= 0.0) {
                // Tout à 0 % : un simple trait plat, sans remplissage.
                brush.SetColor(&fade(p.graph_stroke, k));
                rt.DrawLine(
                    point(SPARK.left, FLAT_Y),
                    point(SPARK.right, FLAT_Y),
                    brush,
                    1.5,
                    &self.round,
                );
            } else {
                let points = spark_points(v.history);
                let area = self.path(&points, true)?;
                let gradient = self.fill_brush(rt, p, v.dark, k)?;
                rt.FillGeometry(&area, &gradient, None);
                let line = self.path(&points, false)?;
                brush.SetColor(&fade(p.graph_stroke, k));
                rt.DrawGeometry(&line, brush, 1.5, &self.round);
            }
        }
        rt.PopAxisAlignedClip();

        let border = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: SPARK.left + 0.5,
                top: SPARK.top + 0.5,
                right: SPARK.right - 0.5,
                bottom: SPARK.bottom - 0.5,
            },
            radiusX: 3.5,
            radiusY: 3.5,
        };
        brush.SetColor(&fade(p.spark_border, k));
        rt.DrawRoundedRectangle(&border, brush, 1.0, None);
        Ok(())
    }

    unsafe fn draw_texts(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        v: &View,
        p: &Palette,
        k: f32,
        unavailable: bool,
    ) -> Result<()> {
        let f = &self.fonts;
        let line_width = TEXT_RIGHT - TEXT_LEFT;

        // Ligne 1 : « GPU », nom de la carte, épingle
        let title_alpha = if unavailable { 0.60 } else { 1.0 };
        brush.SetColor(&fade(p.text_primary, k * title_alpha));
        let title_width = self.text(rt, brush, "GPU", &f.title, TEXT_LEFT, LINE1_BASELINE, 60.0, Align::Leading, false)?;

        let name_x = TEXT_LEFT + title_width + 6.0;
        let (name, color) = if v.name.is_empty() {
            ("Indisponible", p.text_tertiary)
        } else {
            (v.name, p.text_secondary)
        };
        brush.SetColor(&fade(color, k));
        let name_width = (PIN_BUTTON.left - 3.0 - name_x).max(1.0);
        self.text(rt, brush, name, &f.name, name_x, LINE1_BASELINE, name_width, Align::Leading, false)?;

        // Épingle cliquable : pleine au premier plan ; en arrière-plan, vide et
        // visible seulement au survol de la tuile.
        if v.front || v.hovering {
            if v.pin_hot {
                let button = D2D1_ROUNDED_RECT {
                    rect: PIN_BUTTON,
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                brush.SetColor(if v.pin_pressed { &p.button_pressed } else { &p.button_hover });
                rt.FillRoundedRectangle(&button, brush);
            }
            if let Some(icon) = &f.icon {
                let color = match (v.pin_hot, v.pin_pressed, v.front) {
                    (true, false, _) => p.text_primary,
                    (true, true, _) | (false, _, true) => p.text_secondary,
                    (false, _, false) => p.text_tertiary,
                };
                brush.SetColor(&color);
                let glyph = if v.front { PIN_PINNED } else { PIN_UNPINNED };
                self.pin(rt, brush, icon, glyph)?;
            }
        }

        // Ligne 2 : utilisation (valeur phare) et température
        let (value, value_color) = match v.sample.util {
            Some(u) => (format!("{u:.0}{NNBSP}%"), p.text_primary),
            None => (format!("--{NNBSP}%"), p.text_tertiary),
        };
        brush.SetColor(&fade(value_color, k));
        self.text(rt, brush, &value, &f.value, TEXT_LEFT, LINE2_BASELINE, line_width, Align::Leading, true)?;

        let (temp, temp_color, temp_font) = match v.sample.temp {
            Some(t) => {
                let (color, font) = match v.alert {
                    TempAlert::Normal => (p.text_secondary, &f.temp),
                    TempAlert::Warning => (p.warning, &f.temp),
                    TempAlert::Critical => (p.critical, &f.temp_bold),
                };
                (format!("{t}{NNBSP}°C"), color, font)
            }
            None => (format!("--{NNBSP}°C"), p.text_tertiary, &f.temp),
        };
        brush.SetColor(&fade(temp_color, k));
        self.text(rt, brush, &temp, temp_font, TEXT_LEFT, LINE2_BASELINE, line_width, Align::Trailing, true)?;
        Ok(())
    }

    /// Dessine un texte d'une ligne aligné sur une ligne de base ; retourne sa largeur.
    #[allow(clippy::too_many_arguments)]
    unsafe fn text(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        text: &str,
        format: &IDWriteTextFormat,
        x: f32,
        baseline: f32,
        max_width: f32,
        align: Align,
        tabular: bool,
    ) -> Result<f32> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let layout = self.write.CreateTextLayout(&wide, format, max_width, 64.0)?;
        if let Align::Trailing = align {
            layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
        }
        if tabular {
            let range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: wide.len() as u32,
            };
            layout.SetTypography(&self.tabular, range)?;
        }
        let mut lines = [DWRITE_LINE_METRICS::default(); 1];
        let mut count = 0;
        layout.GetLineMetrics(Some(&mut lines), &mut count)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        let origin = point(x, baseline - lines[0].baseline);
        rt.DrawTextLayout(origin, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        Ok(metrics.width)
    }

    unsafe fn pin(
        &self,
        rt: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        icon: &IDWriteTextFormat,
        glyph: &str,
    ) -> Result<()> {
        let wide: Vec<u16> = glyph.encode_utf16().collect();
        let width = PIN_BUTTON.right - PIN_BUTTON.left;
        let height = PIN_BUTTON.bottom - PIN_BUTTON.top;
        let layout = self.write.CreateTextLayout(&wide, icon, width, height)?;
        layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        rt.DrawTextLayout(
            point(PIN_BUTTON.left, PIN_BUTTON.top),
            &layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        Ok(())
    }

    /// Chemin du graphe : zone fermée jusqu'à l'axe 0 % (remplissage) ou ligne ouverte (trait).
    unsafe fn path(&self, points: &[D2D_POINT_2F], closed: bool) -> Result<ID2D1PathGeometry> {
        let geometry = self.d2d.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        if closed {
            sink.BeginFigure(point(SPARK.left, PLOT_BOTTOM), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(points);
            sink.AddLine(point(SPARK.right, PLOT_BOTTOM));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        } else {
            sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLines(&points[1..]);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        }
        sink.Close()?;
        Ok(geometry)
    }

    unsafe fn fill_brush(
        &self,
        rt: &ID2D1RenderTarget,
        p: &Palette,
        dark: bool,
        k: f32,
    ) -> Result<ID2D1LinearGradientBrush> {
        let alphas = if dark {
            [0.38, 0.12, 0.02]
        } else {
            [0.26, 0.08, 0.01]
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: with_alpha(p.graph_stroke, alphas[0] * k),
            },
            D2D1_GRADIENT_STOP {
                position: 0.75,
                color: with_alpha(p.graph_stroke, alphas[1] * k),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: with_alpha(p.graph_stroke, alphas[2] * k),
            },
        ];
        let collection = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: point(0.0, PLOT_TOP),
            endPoint: point(0.0, PLOT_BOTTOM),
        };
        rt.CreateLinearGradientBrush(&props, None, &collection)
    }
}

/// Points du graphe : le plus ancien à gauche, le plus récent à droite.
fn spark_points(history: &VecDeque<Option<f32>>) -> Vec<D2D_POINT_2F> {
    let n = history.len().max(2);
    let step = (SPARK.right - SPARK.left) / (n - 1) as f32;
    history
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let v = v.unwrap_or(0.0).clamp(0.0, 100.0);
            point(
                SPARK.left + i as f32 * step,
                PLOT_BOTTOM - v / 100.0 * (PLOT_BOTTOM - PLOT_TOP),
            )
        })
        .collect()
}

fn point(x: f32, y: f32) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn with_alpha(c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a, ..c }
}

fn fade(c: D2D1_COLOR_F, k: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a: c.a * k, ..c }
}

unsafe fn stroke(
    d2d: &ID2D1Factory,
    cap: D2D1_CAP_STYLE,
    dashes: Option<&[f32]>,
) -> Result<ID2D1StrokeStyle> {
    let props = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: cap,
        endCap: cap,
        dashCap: D2D1_CAP_STYLE_FLAT,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 10.0,
        dashStyle: if dashes.is_some() {
            D2D1_DASH_STYLE_CUSTOM
        } else {
            D2D1_DASH_STYLE_SOLID
        },
        dashOffset: 0.0,
    };
    d2d.CreateStrokeStyle(&props, dashes)
}

unsafe fn text_format(
    write: &IDWriteFactory,
    family: &HSTRING,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat> {
    let format = write.CreateTextFormat(
        family,
        None,
        weight,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("fr-FR"),
    )?;
    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
    Ok(format)
}

unsafe fn system_fonts(write: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    let mut collection = None;
    write
        .GetSystemFontCollection(&mut collection, BOOL::from(false))
        .ok()?;
    collection
}

/// Première famille installée parmi `names`.
fn family(collection: Option<&IDWriteFontCollection>, names: &[&str]) -> Option<HSTRING> {
    let collection = collection?;
    names.iter().map(|n| HSTRING::from(*n)).find(|name| {
        let mut index = 0;
        let mut exists = BOOL::from(false);
        // SAFETY: pointeurs de sortie locaux.
        unsafe { collection.FindFamilyName(name, &mut index, &mut exists) }.is_ok()
            && exists.as_bool()
    })
}
