//! The macOS window and menu bar. Closing the window keeps the app running (so calls and messages
//! still arrive); Quit ends it.

use std::path::PathBuf;

use anyhow::Result;
use muda::{AboutMetadata, Menu, PredefinedMenuItem, Submenu};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
use tao::window::WindowBuilder;
use wry::{
    BackgroundThrottlingPolicy, NewWindowResponse, PermissionKind, PermissionResponse, WebViewBuilder,
};

fn menu() -> Result<Menu> {
    let about = AboutMetadata {
        name: Some("Octropy Cowork".into()),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    };
    let app = Submenu::with_items(
        "Octropy Cowork",
        true,
        &[
            &PredefinedMenuItem::about(None, Some(about)),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::services(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::quit(None),
        ],
    )?;
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )?;
    let view = Submenu::with_items("View", true, &[&PredefinedMenuItem::fullscreen(None)])?;
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::maximize(None),
            &PredefinedMenuItem::close_window(None),
        ],
    )?;
    let menu = Menu::with_items(&[&app, &edit, &view, &window])?;
    window.set_as_windows_menu_for_nsapp();
    Ok(menu)
}

fn open_outside(url: &str) {
    // Only web and mail links leave the app, in the person's own programs.
    if ["http://", "https://", "mailto:"].iter().any(|s| url.starts_with(s)) {
        let _ = std::process::Command::new("/usr/bin/open").arg(url).spawn();
    }
}

/// A name in Downloads that does not overwrite anything.
fn download_target(suggested: &std::path::Path) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let name = suggested.file_name().map(PathBuf::from).unwrap_or_else(|| "download".into());
    let stem = name.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let extension = name.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let folder = home.join("Downloads");
    (1..)
        .map(|n| {
            let number = if n == 1 { String::new() } else { format!(" {n}") };
            folder.join(format!("{stem}{number}{extension}"))
        })
        .find(|p| !p.exists())
        .unwrap_or(folder.join(name))
}

/// Shows the app and runs until Quit. `start` signs the window in; `origin` is the only place it
/// may go.
pub fn run(start: String, origin: String, profile: PathBuf) -> Result<()> {
    let mut events: EventLoop<()> = EventLoop::new();
    events.set_activation_policy(ActivationPolicy::Regular);
    let menu = menu()?;
    menu.init_for_nsapp();
    let window = WindowBuilder::new()
        .with_title("Octropy Cowork")
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .with_min_inner_size(LogicalSize::new(720.0, 480.0))
        .build(&events)?;
    let mut context = wry::WebContext::new(Some(profile));
    let home = origin.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(start)
        .with_accept_first_mouse(true)
        // A closed window keeps listening for calls, so it must not be slowed down.
        .with_background_throttling(BackgroundThrottlingPolicy::Disabled)
        .with_clipboard(true)
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |url| {
            let ours = url.starts_with(&home) || url.starts_with("blob:") || url.starts_with("about:");
            if !ours {
                open_outside(&url);
            }
            ours
        })
        .with_new_window_req_handler(|url, _| {
            open_outside(&url);
            NewWindowResponse::Deny
        })
        .with_permission_handler(|kind| match kind {
            PermissionKind::Camera | PermissionKind::Microphone => PermissionResponse::Allow,
            _ => PermissionResponse::Default,
        })
        .with_download_started_handler(|_, path| {
            *path = download_target(path);
            true
        })
        .build(&window)?;

    events.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep = (&webview, &menu, &context);
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => window.set_visible(false),
            Event::Reopen { .. } => {
                window.set_visible(true);
                window.set_focus();
            }
            _ => {}
        }
    })
}
