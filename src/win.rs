//! Intégration Windows : instance unique, démarrage automatique, notifications, widget de bureau.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Security::Credentials::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Accessibility::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const APP_ID: &str = "Tableau.Kanban";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Lit un secret dans le gestionnaire d'identifiants de Windows.
pub fn read_secret(name: &str) -> Option<String> {
    unsafe {
        let mut found: *mut CREDENTIALW = null_mut();
        if CredReadW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            return None;
        }
        let c = &*found;
        let bytes = if c.CredentialBlobSize == 0 {
            vec![]
        } else {
            std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
        };
        CredFree(found as _);
        String::from_utf8(bytes).ok().filter(|s| !s.is_empty())
    }
}

pub fn write_secret(name: &str, value: &str) -> bool {
    let (mut target, mut user, mut blob) = (wide(name), wide("Tableau"), value.as_bytes().to_vec());
    unsafe {
        let mut c: CREDENTIALW = std::mem::zeroed();
        c.Type = CRED_TYPE_GENERIC;
        c.TargetName = target.as_mut_ptr();
        c.UserName = user.as_mut_ptr();
        c.CredentialBlobSize = blob.len() as u32;
        c.CredentialBlob = blob.as_mut_ptr();
        c.Persist = CRED_PERSIST_LOCAL_MACHINE;
        CredWriteW(&c, 0) != 0
    }
}

pub fn delete_secret(name: &str) {
    unsafe {
        CredDeleteW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0);
    }
}

pub fn hwnd(window: &slint::Window) -> Option<HWND> {
    match window.window_handle().window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

/// Renvoie faux si une instance tourne déjà, après lui avoir demandé de s'afficher.
/// Sinon `on_wake` est appelé, sur un autre fil, à chaque nouveau lancement.
pub fn single_instance(scope: &str, on_wake: impl Fn() + Send + 'static) -> bool {
    unsafe {
        let event = CreateEventW(null(), 0, 0, wide(&format!("Local\\{APP_ID}.{scope}")).as_ptr());
        if event.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Le processus qui démarre a le droit de passer au premier plan : on le cède.
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(event);
            return false;
        }
        let event = event as isize;
        std::thread::spawn(move || {
            while WaitForSingleObject(event as HANDLE, INFINITE) == WAIT_OBJECT_0 {
                on_wake();
            }
        });
        true
    }
}

fn set_reg_string(key: &str, name: &str, value: &str) -> bool {
    let data = wide(value);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        ) == ERROR_SUCCESS
    }
}

pub fn set_autostart(on: bool) -> bool {
    if on {
        let Ok(exe) = std::env::current_exe() else { return false };
        set_reg_string(RUN_KEY, "Tableau", &format!("\"{}\"", exe.display()))
    } else {
        let r = unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide("Tableau").as_ptr())
        };
        r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND
    }
}

/// Déclare le nom et l'icône affichés dans les notifications.
pub fn register_notifications(icon: &Path) {
    let key = format!(r"Software\Classes\AppUserModelId\{APP_ID}");
    set_reg_string(&key, "DisplayName", "Tableau");
    set_reg_string(&key, "IconUri", &icon.display().to_string());
}

/// `buttons` : texte et code de chaque bouton. `on_click` reçoit le code, ou une chaîne vide
/// si c'est la notification elle-même qui est cliquée.
pub fn notify(
    title: &str,
    body: &str,
    buttons: &[(&str, &str)],
    on_click: impl Fn(String) + Send + 'static,
) -> Result<(), String> {
    use tauri_winrt_notification::{Duration, Toast};
    let mut toast = Toast::new(APP_ID).title(title).text1(body).duration(Duration::Long);
    for (label, code) in buttons {
        toast = toast.add_button(label, code);
    }
    toast
        .on_activated(move |code| {
            on_click(code.unwrap_or_default());
            Ok(())
        })
        .show()
        .map_err(|e| e.to_string())
}

/// Ouvre un dossier ou un lien avec l'application par défaut.
pub fn open(target: &str) {
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(target).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

pub fn fatal(message: &str) {
    unsafe {
        MessageBoxW(null_mut(), wide(message).as_ptr(), wide("Tableau").as_ptr(), MB_OK | MB_ICONERROR);
    }
}

pub fn bring_to_front(h: HWND) {
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        SetForegroundWindow(h);
    }
}

pub fn is_foreground(h: HWND) -> bool {
    unsafe { GetForegroundWindow() == h && IsIconic(h) == 0 }
}

/// Retire la fenêtre de la barre des tâches et d'Alt+Tab.
pub fn hide_from_taskbar(h: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let wanted = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
        if ex != wanted {
            ShowWindow(h, SW_HIDE);
            SetWindowLongPtrW(h, GWL_EXSTYLE, wanted as isize);
            ShowWindow(h, SW_SHOW);
        }
    }
}

/// Zone de travail de l'écran où se trouve la souris, en pixels physiques.
pub fn active_work_area() -> RECT {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut info) != 0 {
            info.rcWork
        } else {
            work_area()
        }
    }
}

/// Zone de travail de l'écran principal, en pixels physiques.
pub fn work_area() -> RECT {
    let mut r = RECT::default();
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) };
    r
}

/// Vrai si le rectangle est encore visible sur un écran branché.
pub fn on_screen([x, y, w, h]: [i32; 4]) -> bool {
    let r = RECT { left: x + 20, top: y + 5, right: x + w - 20, bottom: y + h.min(40) };
    unsafe { !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_null() }
}

static WIDGET: AtomicIsize = AtomicIsize::new(0);
/// Vrai pendant que `restack` change lui-même l'ordre du widget.
static PLACING: AtomicBool = AtomicBool::new(false);
const RESTACK_TIMER: usize = 1;

/// Fait de la fenêtre un widget : hors barre des tâches, sans prise de focus, derrière tout le reste.
pub fn make_widget(h: HWND) {
    if WIDGET.swap(h as isize, Ordering::Relaxed) == h as isize {
        return;
    }
    unsafe {
        ShowWindow(h, SW_HIDE);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let ex = (ex | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex as isize);
        remove_frame(h);
        SetWindowSubclass(h, Some(widget_proc), 1, 0);
        ShowWindow(h, SW_SHOWNOACTIVATE);
        restack(h);
    }
}

/// Recale le verre après un changement d'apparence.
pub fn refresh_glass() {
    let h = WIDGET.load(Ordering::Relaxed) as HWND;
    if !h.is_null() {
        crate::glass::follow(h);
    }
}

pub fn is_minimized(h: HWND) -> bool {
    unsafe { IsIconic(h) != 0 }
}

pub fn dark_title_bar(h: HWND, dark: bool) {
    let on = dark as i32;
    unsafe { DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw const on).cast(), 4) };
}

/// Retire ce qui trahit une fenêtre : ombre, contour, coins arrondis.
pub fn remove_frame(h: HWND) {
    unsafe {
        for (attribute, value) in [
            (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED as u32),
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND as u32),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
        ] {
            DwmSetWindowAttribute(h, attribute as u32, (&raw const value).cast(), 4);
        }
    }
}

/// Fenêtre qui porte le fond d'écran et les icônes.
fn desktop() -> HWND {
    let view = wide("SHELLDLL_DefView");
    unsafe {
        let progman = FindWindowW(wide("Progman").as_ptr(), null());
        if !progman.is_null() && !FindWindowExW(progman, null_mut(), view.as_ptr(), null()).is_null() {
            return progman;
        }
        let class = wide("WorkerW");
        let mut worker = null_mut();
        loop {
            worker = FindWindowExW(null_mut(), worker, class.as_ptr(), null());
            if worker.is_null() {
                return progman;
            }
            if !FindWindowExW(worker, null_mut(), view.as_ptr(), null()).is_null() {
                return worker;
            }
        }
    }
}

/// Pose le widget juste devant le bureau, donc derrière toutes les autres fenêtres.
///
/// Le bureau est d'ordinaire tout au fond, mais « Afficher le bureau » (Win+D) le remonte.
/// Le widget le suit dans les deux cas, sans jamais devenir « toujours visible ».
fn restack(h: HWND) {
    unsafe {
        let desktop = desktop();
        let mut above = if desktop.is_null() { null_mut() } else { GetWindow(desktop, GW_HWNDPREV) };
        let mut in_place = false;
        while !above.is_null() && (above == h || crate::glass::is_glass(above)) {
            in_place |= above == h;
            above = GetWindow(above, GW_HWNDPREV);
        }
        if !in_place {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            PLACING.store(true, Ordering::Relaxed);
            if desktop.is_null() {
                SetWindowPos(h, HWND_BOTTOM, 0, 0, 0, 0, flags);
            } else if above.is_null() || GetWindowLongPtrW(above, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 {
                // Aucune fenêtre normale devant le bureau : tête des fenêtres normales.
                SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, flags);
                SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
            } else {
                SetWindowPos(h, above, 0, 0, 0, 0, flags);
            }
            PLACING.store(false, Ordering::Relaxed);
        }
    }
    crate::glass::follow(h);
}

unsafe extern "system" fn widget_proc(
    h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize,
) -> LRESULT {
    // Messages non documentés par lesquels le thème redessine titre et cadre.
    const WM_NCUAHDRAWCAPTION: u32 = 0xAE;
    const WM_NCUAHDRAWFRAME: u32 = 0xAF;
    unsafe {
        // Sans cela, Windows repeint un cadre de fenêtre à chaque changement de focus.
        match msg {
            WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return 0,
            WM_NCACTIVATE => return 1,
            _ => {}
        }
        if msg == WM_TIMER && wp == RESTACK_TIMER {
            KillTimer(h, RESTACK_TIMER);
            restack(h);
            return 0;
        }
        // Seul `restack` décide de l'ordre : ni clic ni déplacement ne fait remonter le widget.
        if msg == WM_WINDOWPOSCHANGING && !PLACING.load(Ordering::Relaxed) {
            (*(lp as *mut WINDOWPOS)).flags |= SWP_NOZORDER;
        }
        let result = DefSubclassProc(h, msg, wp, lp);
        if msg == WM_WINDOWPOSCHANGED {
            crate::glass::follow(h);
        }
        result
    }
}

/// Replace le widget à chaque changement de fenêtre active : c'est là que le bureau change de rang.
pub fn watch_desktop() {
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK, _event: u32, _h: HWND, _obj: i32, _child: i32, _thread: u32, _time: u32,
) {
    crate::foreground_changed();
    let widget = WIDGET.load(Ordering::Relaxed) as HWND;
    unsafe {
        if widget.is_null() || IsWindow(widget) == 0 {
            return;
        }
        restack(widget);
        // Windows finit parfois de réordonner les fenêtres après avoir prévenu : second passage.
        SetTimer(widget, RESTACK_TIMER, 200, None);
    }
}
