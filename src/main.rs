#![windows_subsystem = "windows"]
#![allow(non_snake_case)]

use gpui::{prelude::*, *};
use std::os::windows::process::CommandExt;
use std::process::Command;

// (package name, display name). Only apps listed here can ever be removed.
const APPS: &[(&str, &str)] = &[
    ("Clipchamp.Clipchamp", "Clipchamp"),
    ("Microsoft.BingNews", "News"),
    ("Microsoft.BingWeather", "Weather"),
    ("Microsoft.BingSearch", "Bing Search"),
    ("Microsoft.Copilot", "Copilot"),
    ("Microsoft.GamingApp", "Xbox"),
    ("Microsoft.GetHelp", "Get Help"),
    ("Microsoft.MicrosoftOfficeHub", "Microsoft 365 Copilot"),
    ("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection"),
    ("Microsoft.MicrosoftStickyNotes", "Sticky Notes"),
    ("Microsoft.OutlookForWindows", "Outlook (new)"),
    ("Microsoft.PowerAutomateDesktop", "Power Automate"),
    ("Microsoft.Todos", "Microsoft To Do"),
    ("Microsoft.Windows.DevHome", "Dev Home"),
    ("Microsoft.WindowsAlarms", "Clock"),
    ("Microsoft.WindowsCamera", "Camera"),
    ("Microsoft.WindowsFeedbackHub", "Feedback Hub"),
    ("Microsoft.WindowsSoundRecorder", "Sound Recorder"),
    ("Microsoft.YourPhone", "Phone Link"),
    ("Microsoft.ZuneMusic", "Media Player"),
    ("MicrosoftCorporationII.QuickAssist", "Quick Assist"),
    ("MSTeams", "Microsoft Teams"),
];

fn powershell(script: &str) -> Result<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let output = Command::new(format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("$ErrorActionPreference='Stop'; {script}"))
        .creation_flags(0x0800_0000) // no console window
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(error.lines().next().unwrap_or("Unknown error").to_string())
    }
}

fn is_admin() -> bool {
    powershell(
        "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent())\
         .IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)",
    )
    .is_ok_and(|s| s.trim() == "True")
}

// Installed for any user, or provisioned for future users.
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
    // Deprovision first so new accounts don't get it, then remove for all users.
    powershell(&format!(
        "Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq '{package}' | \
         Remove-AppxProvisionedPackage -Online | Out-Null; \
         Get-AppxPackage -AllUsers -Name '{package}' | Remove-AppxPackage -AllUsers"
    ))
    .map(|_| ())
}

struct Unistaller {
    apps: Vec<usize>,
    selected: Vec<usize>,
    status: String,
    busy: bool,
    confirming: bool,
}

impl Unistaller {
    fn load(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async {
                    if !is_admin() {
                        return Err("Close this, then right-click Unistaller.exe and choose Run as administrator.".into());
                    }
                    present_apps()
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(apps) => {
                        this.status = format!("{} removable apps found", apps.len());
                        this.apps = apps;
                    }
                    Err(e) => this.status = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            apps: vec![],
            selected: vec![],
            status: "Scanning...".into(),
            busy: true,
            confirming: false,
        }
    }

    fn click_uninstall(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.selected.is_empty() {
            return;
        }
        if !self.confirming {
            self.confirming = true;
            self.status = "This removes the apps and their data for ALL users.".into();
            cx.notify();
            return;
        }
        self.confirming = false;
        self.busy = true;
        let queue = std::mem::take(&mut self.selected);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mut failures = Vec::new();
            for i in queue {
                let (package, label) = APPS[i];
                this.update(cx, |this, cx| {
                    this.status = format!("Removing {label}...");
                    cx.notify();
                })
                .ok();
                if let Err(e) = cx.background_spawn(async move { remove(package) }).await {
                    failures.push(format!("{label}: {e}"));
                }
            }
            // Rescan so the list shows what is really left.
            let left = cx.background_spawn(async { present_apps() }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.status = if failures.is_empty() {
                    "Done.".into()
                } else {
                    format!("Failed: {}", failures.join(" | "))
                };
                match left {
                    Ok(apps) => this.apps = apps,
                    Err(e) => this.status = e,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Unistaller {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .apps
            .iter()
            .map(|&i| {
                let checked = self.selected.contains(&i);
                div()
                    .id(i)
                    .flex()
                    .gap_3()
                    .p_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x333333)))
                    .child(if checked { "☑" } else { "☐" })
                    .child(APPS[i].1)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.busy {
                            return;
                        }
                        match this.selected.iter().position(|&s| s == i) {
                            Some(at) => {
                                this.selected.remove(at);
                            }
                            None => this.selected.push(i),
                        }
                        this.confirming = false;
                        cx.notify();
                    }))
            })
            .collect();

        let count = self.selected.len();
        let label = if self.confirming {
            format!("Click again to remove {count}")
        } else {
            format!("Uninstall selected ({count})")
        };
        let enabled = !self.busy && count > 0;

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x202020))
            .text_color(rgb(0xf0f0f0))
            .child(div().text_2xl().child("Unistaller"))
            .child(div().id("list").flex_1().min_h_0().overflow_y_scroll().children(rows))
            .child(div().text_sm().child(self.status.clone()))
            .child(
                div()
                    .id("uninstall")
                    .flex()
                    .justify_center()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(if enabled { 0xc42b1c } else { 0x444444 }))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| this.click_uninstall(cx))),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(520.), px(680.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| cx.new(Unistaller::load))
            .expect("failed to open window");
        cx.activate(true);
    });
}
