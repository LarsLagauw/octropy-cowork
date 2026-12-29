//! The macOS window and menu bar. Closing the window keeps the app running (so calls and messages
//! still arrive); Quit ends it.

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::Result;
use muda::{AboutMetadata, Menu, PredefinedMenuItem, Submenu};
use objc2_app_kit::{NSWindow, NSWindowButton};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::platform::macos::{
    ActivationPolicy, EventLoopExtMacOS, WindowBuilderExtMacOS, WindowExtMacOS,
};
use tao::window::{Theme, Window, WindowBuilder};
use wry::{
    BackgroundThrottlingPolicy, NewWindowResponse, PermissionKind, PermissionResponse, WebViewBuilder,
    WebViewBuilderExtDarwin,
};

/// How far down the page's title bar centers its own buttons (`DesktopTitleBar`).
const TITLE_BAR_CENTER: f64 = 22.0;

/// The inset that puts the close, minimize and zoom buttons on that line. It counts from the
/// buttons' standard place, which differs between versions of macOS.
fn traffic_lights(window: &Window) -> LogicalPosition<f64> {
    // SAFETY: tao keeps the NSWindow alive as long as `window`, and this is the main thread.
    let native = unsafe { &*window.ns_window().cast::<NSWindow>() };
    let y = native.standardWindowButton(NSWindowButton::CloseButton).map_or(20.0, |close| {
        let frame = close.frame();
        TITLE_BAR_CENTER + frame.origin.y - frame.size.height / 2.0
    });
    LogicalPosition::new(16.0, y)
}

/// Tells the page that the window has no title bar of its own, and moves the window when an
/// empty part of the page's title bar (`data-tauri-drag-region`) is dragged.
const TITLE_BAR: &str = r#"
Object.defineProperty(window, '__COWORK_OVERLAY_TITLE_BAR__', { value: true });
(() => {
  const onBar = (e) => e.button === 0 && e.target instanceof Element && e.target.hasAttribute('data-tauri-drag-region');
  let second;
  addEventListener('mousedown', (e) => {
    second = undefined;
    if (!onBar(e)) return;
    e.preventDefault();
    if (e.detail === 1) window.ipc.postMessage('drag');
    if (e.detail === 2) second = [e.screenX, e.screenY];
  });
  addEventListener('mouseup', (e) => {
    if (second && onBar(e) && e.screenX === second[0] && e.screenY === second[1]) window.ipc.postMessage('zoom');
    second = undefined;
  });
})();
"#;

fn title_bar_message(window: &Window, message: &str) {
    match message {
        "drag" => {
            let _ = window.drag_window();
        }
        "zoom" => window.set_maximized(!window.is_maximized()),
        _ => {}
    }
}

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
    // Tests open the window behind whatever the person is doing.
    let behind = std::env::var_os("COWORK_BEHIND").is_some();
    events.set_activate_ignoring_other_apps(!behind);
    let menu = menu()?;
    menu.init_for_nsapp();
    let window = WindowBuilder::new()
        .with_title("Octropy Cowork")
        .with_focused(!behind)
        .with_inner_size(LogicalSize::new(1280.0, 840.0))
        .with_min_inner_size(LogicalSize::new(720.0, 480.0))
        // The page is drawn up to the top edge, under the window's buttons.
        .with_titlebar_transparent(true)
        .with_fullsize_content_view(true)
        .with_title_hidden(true)
        .build(&events)?;
    let window = Rc::new(window);
    let lights = traffic_lights(&window);
    window.set_traffic_light_inset(lights);
    let titled = window.clone();
    // Shown until the page has painted: its own background (`--bs-page` in index.html).
    let page = match window.theme() {
        Theme::Dark => (0x0e, 0x0e, 0x0e, 0xff),
        _ => (0xf3, 0xf3, 0xf3, 0xff),
    };
    window.set_background_color(Some(page));
    let mut context = wry::WebContext::new(Some(profile));
    let home = origin.clone();
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(start)
        .with_background_color(page)
        .with_traffic_light_inset(lights)
        .with_initialization_script(TITLE_BAR)
        .with_ipc_handler(move |request| title_bar_message(&titled, request.body()))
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
