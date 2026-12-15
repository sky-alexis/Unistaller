#![windows_subsystem = "windows"]
#![allow(non_snake_case)]

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

// (nom du paquet, nom affiché). Seules ces applications peuvent être supprimées.
const APPS: &[(&str, &str)] = &[
    ("Clipchamp.Clipchamp", "Clipchamp"),
    ("Microsoft.BingNews", "Actualités"),
    ("Microsoft.BingWeather", "Météo"),
    ("Microsoft.BingSearch", "Recherche Bing"),
    ("Microsoft.Copilot", "Copilot"),
    ("Microsoft.GamingApp", "Xbox"),
    ("Microsoft.GetHelp", "Obtenir de l’aide"),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365 Copilot"),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection"),
    ("Microsoft.MicrosoftStickyNotes", "Pense-bêtes"),
    ("Microsoft.OutlookForWindows", "Outlook (nouveau)"),
    ("Microsoft.PowerAutomateDesktop", "Power Automate"),
    ("Microsoft.Todos", "Microsoft To Do"),
    ("Microsoft.Windows.DevHome", "Dev Home"),
    ("Microsoft.WindowsAlarms", "Horloge"),
    ("Microsoft.WindowsCamera", "Caméra"),
    ("Microsoft.WindowsFeedbackHub", "Hub de commentaires"),
    ("Microsoft.WindowsSoundRecorder", "Enregistreur vocal"),
    ("Microsoft.YourPhone", "Mobile connecté"),
    ("Microsoft.ZuneMusic", "Lecteur multimédia"),
    ("MicrosoftCorporationII.QuickAssist", "Assistance rapide"),
    ("MSTeams", "Microsoft Teams"),
];

type Handle = *mut c_void;
type WndProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct WndClass {
    style: u32, proc_: WndProc, cls_extra: i32, wnd_extra: i32, instance: Handle,
    icon: Handle, cursor: Handle, background: Handle, menu: *const u16, name: *const u16,
}
#[repr(C)]
struct Msg { hwnd: Handle, message: u32, wparam: usize, lparam: isize, time: u32, x: i32, y: i32 }

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
}
#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(class: *const WndClass) -> u16;
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32,
        x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle,
        instance: Handle, param: *const c_void) -> Handle;
    fn DefWindowProcW(h: Handle, m: u32, w: usize, l: isize) -> isize;
    fn DestroyWindow(h: Handle) -> i32;
    fn GetMessageW(msg: *mut Msg, h: Handle, min: u32, max: u32) -> i32;
    fn IsDialogMessageW(h: Handle, msg: *mut Msg) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostQuitMessage(code: i32);
    fn PostMessageW(h: Handle, m: u32, w: usize, l: isize) -> i32;
    fn SendMessageW(h: Handle, m: u32, w: usize, l: isize) -> isize;
    fn GetDlgItem(parent: Handle, id: i32) -> Handle;
    fn EnableWindow(h: Handle, enable: i32) -> i32;
    fn SetWindowTextW(h: Handle, text: *const u16) -> i32;
    fn MessageBoxW(h: Handle, text: *const u16, title: *const u16, flags: u32) -> i32;
    fn LoadCursorW(instance: Handle, name: usize) -> Handle;
}
#[link(name = "gdi32")]
extern "system" {
    fn GetStockObject(index: i32) -> Handle;
}

const BUTTON: i32 = 1;
const STATUS: i32 = 2;
const FIRST_BOX: i32 = 100;
const DONE: u32 = 0x8000;
const PROGRESS: u32 = 0x8001;

static BUSY: AtomicBool = AtomicBool::new(false);
static RESULT: Mutex<(Vec<usize>, String)> = Mutex::new((Vec::new(), String::new()));

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn powershell(script: &str) -> Result<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let output = Command::new(format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("$ErrorActionPreference='Stop'; {script}"))
        .creation_flags(0x0800_0000) // pas de console
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(error.lines().next().unwrap_or("Erreur inconnue").to_string())
    }
}

fn is_admin() -> bool {
    powershell(
        "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent())\
         .IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)",
    )
    .is_ok_and(|s| s.trim() == "True")
}

fn present_apps() -> Result<Vec<usize>, String> {
    let names = powershell(
        "Get-AppxPackage -AllUsers | ForEach-Object Name; \
         Get-AppxProvisionedPackage -Online | ForEach-Object DisplayName",
    )?;
    Ok((0..APPS.len())
        .filter(|&i| names.lines().any(|n| n.trim() == APPS[i].0))
        .collect())
}

fn remove(package: &str) -> Result<(), String> {
    powershell(&format!(
        "Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq '{package}' | \
         Remove-AppxProvisionedPackage -Online | Out-Null; \
         Get-AppxPackage -AllUsers -Name '{package}' | Remove-AppxPackage -AllUsers"
    ))
    .map(|_| ())
}

unsafe fn set_status(window: Handle, text: &str) {
    SetWindowTextW(GetDlgItem(window, STATUS), wide(text).as_ptr());
}

// Travaille en arrière-plan pour que la fenêtre reste réactive.
unsafe fn start_work(window: Handle, queue: Vec<usize>) {
    BUSY.store(true, Ordering::SeqCst);
    EnableWindow(GetDlgItem(window, BUTTON), 0);
    for i in 0..APPS.len() {
        EnableWindow(GetDlgItem(window, FIRST_BOX + i as i32), 0);
    }
    let hwnd = window as isize;
    std::thread::spawn(move || {
        let result = if !is_admin() {
            (Vec::new(), "Fermez, puis clic droit > Exécuter en tant qu’administrateur.".to_string())
        } else {
            let mut errors = Vec::new();
            for i in queue {
                unsafe { PostMessageW(hwnd as Handle, PROGRESS, i, 0) };
                if let Err(e) = remove(APPS[i].0) {
                    errors.push(format!("{} : {e}", APPS[i].1));
                }
            }
            match present_apps() {
                Ok(apps) if errors.is_empty() => {
                    let text = format!("Prêt. {} applications supprimables.", apps.len());
                    (apps, text)
                }
                Ok(apps) => (apps, format!("Échec : {}", errors.join(" | "))),
                Err(e) => (Vec::new(), e),
            }
        };
        *RESULT.lock().unwrap() = result;
        unsafe { PostMessageW(hwnd as Handle, DONE, 0, 0) };
    });
}

unsafe fn finish_work(window: Handle) {
    let (apps, text) = RESULT.lock().unwrap().clone();
    for i in 0..APPS.len() {
        let check = GetDlgItem(window, FIRST_BOX + i as i32);
        SendMessageW(check, 0x00F1, 0, 0); // décocher
        EnableWindow(check, apps.contains(&i) as i32);
    }
    EnableWindow(GetDlgItem(window, BUTTON), (!apps.is_empty()) as i32);
    set_status(window, &text);
    BUSY.store(false, Ordering::SeqCst);
}

unsafe fn uninstall(window: Handle) {
    let queue: Vec<usize> = (0..APPS.len())
        .filter(|&i| SendMessageW(GetDlgItem(window, FIRST_BOX + i as i32), 0x00F0, 0, 0) == 1)
        .collect();
    if queue.is_empty() {
        set_status(window, "Cochez au moins une application.");
        return;
    }
    let text = wide(&format!(
        "Supprimer {} application(s) et leurs données pour TOUS les utilisateurs ?",
        queue.len()
    ));
    // Oui/Non, icône d’avertissement, « Non » par défaut
    if MessageBoxW(window, text.as_ptr(), wide("Unistaller").as_ptr(), 0x134) == 6 {
        start_work(window, queue);
    }
}

unsafe fn child(parent: Handle, class: &str, text: &str, style: u32, rect: [i32; 4], id: i32) {
    let h = CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), 0x50000000 | style,
        rect[0], rect[1], rect[2], rect[3], parent, id as usize as Handle,
        GetModuleHandleW(null()), null());
    SendMessageW(h, 0x0030, GetStockObject(17) as usize, 1); // police système
}

unsafe extern "system" fn window_proc(window: Handle, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        0x0001 => {
            for (i, (_, label)) in APPS.iter().enumerate() {
                let x = 20 + (i / 11) as i32 * 260;
                let y = 16 + (i % 11) as i32 * 28;
                child(window, "BUTTON", label, 0x10003, [x, y, 240, 24], FIRST_BOX + i as i32);
            }
            child(window, "STATIC", "Analyse en cours...", 0, [20, 334, 500, 48], STATUS);
            child(window, "BUTTON", "Désinstaller la sélection", 0x10000, [20, 390, 500, 36], BUTTON);
            start_work(window, Vec::new());
            0
        }
        0x0111 => {
            if (w & 0xFFFF) as i32 == BUTTON && !BUSY.load(Ordering::SeqCst) {
                uninstall(window);
            }
            0
        }
        PROGRESS => {
            set_status(window, &format!("Suppression de {}...", APPS[w].1));
            0
        }
        DONE => {
            finish_work(window);
            0
        }
        0x0010 => {
            // Ne pas fermer pendant une opération
            if !BUSY.load(Ordering::SeqCst) {
                DestroyWindow(window);
            }
            0
        }
        0x0002 => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(window, msg, w, l),
    }
}

fn main() {
    unsafe {
        let instance = GetModuleHandleW(null());
        let name = wide("UnistallerWindow");
        let class = WndClass {
            style: 0, proc_: window_proc, cls_extra: 0, wnd_extra: 0, instance,
            icon: null_mut(), cursor: LoadCursorW(null_mut(), 32512),
            background: 16 as Handle, menu: null(), name: name.as_ptr(),
        };
        RegisterClassW(&class);
        let window = CreateWindowExW(0, name.as_ptr(), wide("Unistaller").as_ptr(), 0x10CA0000,
            200, 100, 556, 480, null_mut(), null_mut(), instance, null());
        let mut msg: Msg = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(window, &mut msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
