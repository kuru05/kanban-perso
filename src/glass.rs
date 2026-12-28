//! Panneaux « Liquid Glass » du widget.
//!
//! Une fenêtre compagnon, placée juste derrière le widget, demande à Windows de flouter en direct
//! ce qui se trouve dessous. Le calcul est fait par le compositeur : rien à redessiner ici.

use std::cell::RefCell;
use std::ffi::c_void;
use windows::System::DispatcherQueueController;
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::*;
use windows::core::{Interface, Result};
use windows_numerics::{Vector2, Vector3};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// Géométrie du widget (ui/app.slint et ui/board.slint), en pixels logiques.
const PADDING: f32 = 8.0;
const HEADER: f32 = 28.0;
const GAP: f32 = 6.0;
/// Nombre de colonnes que le widget sait afficher.
pub const COLUMNS: usize = 10;

/// Teintes proposées ; la première dépend du thème.
pub const TINTS: [(u8, u8, u8); 7] = [
    (18, 20, 28),
    (30, 90, 200),
    (110, 60, 190),
    (200, 60, 130),
    (20, 130, 110),
    (190, 95, 25),
    (0, 0, 0),
];

/// Ce que le verre doit savoir de l'apparence du widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub enabled: bool,
    pub dark: bool,
    pub tint: usize,
    pub opacity: i32,
    pub radius: f32,
    pub header: bool,
    pub columns: usize,
}

struct Panel {
    root: ContainerVisual,
    clip: CompositionRoundedRectangleGeometry,
    rim: ShapeVisual,
    rim_shape: CompositionRoundedRectangleGeometry,
    rim_stroke: CompositionSpriteShape,
}

struct Glass {
    hwnd: windows_sys::Win32::Foundation::HWND,
    panels: Vec<Panel>,
    tint: CompositionColorBrush,
    options: Options,
    // Doivent vivre aussi longtemps que la fenêtre.
    _target: DesktopWindowTarget,
    _queue: Option<DispatcherQueueController>,
}

thread_local! {
    static GLASS: RefCell<Option<Glass>> = const { RefCell::new(None) };
}

fn white(alpha: u8) -> Color {
    Color { A: alpha, R: 255, G: 255, B: 255 }
}

fn tint_color(o: &Options) -> Color {
    let (r, g, b) = match o.tint {
        0 if !o.dark => (255, 255, 255),
        i => TINTS[i.min(TINTS.len() - 1)],
    };
    Color { A: (o.opacity.clamp(0, 100) * 255 / 100) as u8, R: r, G: g, B: b }
}

/// Dégradé linéaire en coordonnées relatives (0 à 1).
fn gradient(c: &Compositor, end: Vector2, stops: &[(f32, u8)]) -> Result<CompositionLinearGradientBrush> {
    let brush = c.CreateLinearGradientBrush()?;
    brush.SetStartPoint(Vector2 { x: 0.0, y: 0.0 })?;
    brush.SetEndPoint(end)?;
    for (at, alpha) in stops {
        brush.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(*at, white(*alpha))?)?;
    }
    Ok(brush)
}

fn panel(c: &Compositor, tint: &CompositionColorBrush) -> Result<Panel> {
    let fill = Vector2 { x: 1.0, y: 1.0 };
    let root = c.CreateContainerVisual()?;
    let clip = c.CreateRoundedRectangleGeometry()?;
    root.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;

    // Du fond vers l'avant : flou, teinte, reflet venant du haut.
    let sheen = gradient(c, Vector2 { x: 0.0, y: 1.0 }, &[(0.0, 58), (0.12, 20), (0.6, 6), (1.0, 26)])?;
    for brush in [
        c.CreateHostBackdropBrush()?.cast::<CompositionBrush>()?,
        tint.cast()?,
        sheen.cast()?,
    ] {
        let layer = c.CreateSpriteVisual()?;
        layer.SetRelativeSizeAdjustment(fill)?;
        layer.SetBrush(&brush)?;
        root.Children()?.InsertAtTop(&layer)?;
    }

    // Arête lumineuse en haut à gauche et en bas à droite, comme sur une plaque de verre épaisse.
    let rim = c.CreateShapeVisual()?;
    rim.SetRelativeSizeAdjustment(fill)?;
    let rim_shape = c.CreateRoundedRectangleGeometry()?;
    let rim_stroke = c.CreateSpriteShapeWithGeometry(&rim_shape)?;
    rim_stroke.SetStrokeBrush(&gradient(c, fill, &[(0.0, 215), (0.3, 50), (0.7, 30), (1.0, 150)])?)?;
    rim.Shapes()?.Append(&rim_stroke)?;
    root.Children()?.InsertAtTop(&rim)?;
    Ok(Panel { root, clip, rim, rim_shape, rim_stroke })
}

fn create(options: Options) -> Result<Glass> {
    unsafe {
        // Le compositeur exige une file de messages WinRT ; winit peut déjà en avoir créé une.
        let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })
        .ok();
        let class: Vec<u16> = "Static\0".encode_utf16().collect();
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class.as_ptr(),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        crate::win::remove_frame(hwnd);
        let on = 1i32;
        DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH as u32, (&raw const on).cast(), 4);

        let c = Compositor::new()?;
        let target = c
            .cast::<ICompositorDesktopInterop>()?
            .CreateDesktopWindowTarget(HWND(hwnd as *mut c_void), false)?;
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let tint = c.CreateColorBrushWithColor(tint_color(&options))?;
        let mut panels = Vec::new();
        for _ in 0..=COLUMNS {
            let p = panel(&c, &tint)?;
            root.Children()?.InsertAtTop(&p.root)?;
            panels.push(p);
        }
        Ok(Glass { hwnd, panels, tint, options, _target: target, _queue: queue })
    }
}

/// x, y, largeur, hauteur de l'en-tête (nulle s'il est masqué) puis des colonnes affichées,
/// en pixels logiques.
fn layout(w: f32, h: f32, header: bool, columns: usize) -> Vec<[f32; 4]> {
    let inner = w - 2.0 * PADDING;
    let col = (inner - GAP * (columns as f32 - 1.0)) / columns as f32;
    let top = PADDING + if header { HEADER + GAP } else { 0.0 };
    std::iter::once([PADDING, PADDING, inner, if header { HEADER } else { 0.0 }])
        .chain((0..columns).map(|i| [PADDING + i as f32 * (col + GAP), top, col, h - top - PADDING]))
        .collect()
}

impl Glass {
    fn arrange(&self, w: f32, h: f32, scale: f32) -> Result<()> {
        let o = &self.options;
        let rects = layout(w / scale, h / scale, o.header, o.columns.clamp(1, COLUMNS));
        for (i, p) in self.panels.iter().enumerate() {
            let r = rects.get(i).copied().unwrap_or_default();
            p.root.SetIsVisible(r[3] > 0.0)?;
            if r[3] <= 0.0 {
                continue;
            }
            let [x, y, w, h] = r.map(|v| (v * scale).round());
            let size = Vector2 { x: w.max(1.0), y: h.max(1.0) };
            let radius = (o.radius * scale).min(h / 2.0).max(1.0);
            let line = 1.4 * scale;
            p.root.SetOffset(Vector3 { x, y, z: 0.0 })?;
            p.root.SetSize(size)?;
            p.clip.SetSize(size)?;
            p.clip.SetCornerRadius(Vector2 { x: radius, y: radius })?;
            p.rim.SetSize(Vector2 { x: 0.0, y: 0.0 })?;
            p.rim_shape.SetOffset(Vector2 { x: line / 2.0, y: line / 2.0 })?;
            p.rim_shape.SetSize(Vector2 { x: size.x - line, y: size.y - line })?;
            p.rim_shape.SetCornerRadius(Vector2 { x: (radius - line / 2.0).max(0.0), y: (radius - line / 2.0).max(0.0) })?;
            p.rim_stroke.SetStrokeThickness(line)?;
        }
        Ok(())
    }
}

/// Applique l'apparence ; crée les panneaux au premier appel. Sans effet si Windows ne le permet pas :
/// le widget reste alors simplement transparent.
pub fn configure(options: Options) {
    GLASS.with(|g| {
        let mut g = g.borrow_mut();
        match g.as_mut() {
            Some(glass) => {
                let _ = glass.tint.SetColor(tint_color(&options));
                glass.options = options;
            }
            None if !options.enabled => {}
            None => *g = create(options).ok(),
        }
    });
}

/// Vrai si `h` est la fenêtre des panneaux de verre.
pub fn is_glass(h: windows_sys::Win32::Foundation::HWND) -> bool {
    GLASS.with(|g| g.try_borrow().is_ok_and(|g| g.as_ref().is_some_and(|g| g.hwnd == h)))
}

/// Suit la place du widget et reste juste derrière lui.
pub fn follow(widget: windows_sys::Win32::Foundation::HWND) {
    GLASS.with(|g| {
        // Un appel imbriqué (message envoyé pendant SetWindowPos) n'a rien à faire de plus.
        let Ok(g) = g.try_borrow() else { return };
        let Some(glass) = g.as_ref() else { return };
        unsafe {
            if !glass.options.enabled || IsWindowVisible(widget) == 0 {
                ShowWindow(glass.hwnd, SW_HIDE);
                return;
            }
            let mut r = RECT::default();
            GetWindowRect(widget, &mut r);
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let scale = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(widget) as f32 / 96.0;
            let _ = glass.arrange(w as f32, h as f32, scale);
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(glass.hwnd, widget, r.left, r.top, w, h, flags);
        }
    });
}
