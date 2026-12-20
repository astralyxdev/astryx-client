// Release builds on Windows have no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod admin;
mod app;
mod apps;
mod log;
mod platform;
mod proxy;
mod startup;
mod theme;
#[cfg(any(target_os = "macos", windows))]
mod tray;
mod ui;

use gpui::{
    Application, App, AppContext, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds,
    WindowOptions, actions, point, px, size,
};

actions!(astryx, [Quit, Hide]);

fn main() {
    log::init();
    // Started by launchd as the network helper (root): no window.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--helper") {
        #[cfg(target_os = "macos")]
        let served = {
            let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
            // SAFETY: getuid has no preconditions.
            let uid = value("--uid").and_then(|u| u.parse().ok()).unwrap_or(unsafe { libc::getuid() });
            let socket = value("--socket").map(String::as_str).unwrap_or(proxy::helper::SOCKET);
            proxy::helper::serve(socket, uid)
        };
        #[cfg(windows)]
        let served = proxy::helper::serve();
        if let Err(e) = served {
            log::error("helper", format!("can't serve: {e}"));
            std::process::exit(1);
        }
        return;
    }
    log::info("app", concat!("Astryx ", env!("CARGO_PKG_VERSION"), " starting"));
    proxy::system_proxy::recover();
    proxy::xcore::stop_leftovers();
    proxy::mihomo::stop_leftovers();
    Application::new().with_assets(ui::icons::Assets).run(|cx: &mut App| {
        ui::text_input::bind_keys(cx);
        app::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("secondary-q", Quit, None),
            KeyBinding::new("secondary-w", Hide, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Hide, cx| platform::hide_window(cx));
        cx.set_menus(vec![Menu {
            name: "Astryx".into(),
            items: vec![
                MenuItem::action("Create Server…", app::CreateServer),
                MenuItem::action("Add Existing Server…", app::AddSource),
                MenuItem::separator(),
                MenuItem::action("Update All Subscriptions", app::ReloadAll),
                MenuItem::action("Developer Mode", app::ToggleDevMode),
                MenuItem::separator(),
                MenuItem::action("Close Window", Hide),
                MenuItem::action("Quit Astryx", Quit),
            ],
        }]);
        let bounds = Bounds::centered(None, size(px(1000.), px(680.)), cx);
        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.), px(460.))),
                // macOS: content under a transparent title bar, beside the
                // traffic lights. Windows: the system's title bar.
                titlebar: Some(TitlebarOptions {
                    title: Some("Astryx".into()),
                    appears_transparent: cfg!(target_os = "macos"),
                    traffic_light_position: Some(point(px(16.), px(13.))),
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::AstryxApp::new(window, cx)),
        )
        .unwrap_or_else(|error| {
            let message = format!("Could not open the Astryx window.\n\n{error:#}");
            log::error("app", &message);
            #[cfg(windows)]
            {
                use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
                let title: Vec<_> = "Astryx\0".encode_utf16().collect();
                let text: Vec<_> = message.encode_utf16().chain([0]).collect();
                // Both UTF-16 buffers live until the modal dialog returns.
                unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
            }
            std::process::exit(1);
        });
        // Closing the window hides Astryx instead: the connection (and TUN)
        // keeps running, the tray stays, and Open brings the window back.
        // Quitting (tray or ⌘Q) is what ends the connection.
        window
            .update(cx, |_, window, cx| {
                window.on_window_should_close(cx, |_, cx| {
                    platform::hide_window(cx);
                    false
                });
            })
            .ok();
        cx.activate(true);
    });
}
