mod app;
mod apps;
mod log;
mod proxy;
mod theme;
#[cfg(target_os = "macos")]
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
        let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
        // SAFETY: getuid has no preconditions.
        let uid = value("--uid").and_then(|u| u.parse().ok()).unwrap_or(unsafe { libc::getuid() });
        let socket = value("--socket").map(String::as_str).unwrap_or(proxy::helper::SOCKET);
        if let Err(e) = proxy::helper::serve(socket, uid) {
            log::error("helper", format!("can't serve: {e}"));
            std::process::exit(1);
        }
        return;
    }
    log::info("app", concat!("Astryx ", env!("CARGO_PKG_VERSION"), " starting"));
    proxy::system_proxy::recover();
    Application::new().with_assets(ui::icons::Assets).run(|cx: &mut App| {
        ui::text_input::bind_keys(cx);
        app::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("secondary-q", Quit, None),
            KeyBinding::new("secondary-w", Hide, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.set_menus(vec![Menu {
            name: "Astryx".into(),
            items: vec![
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
                titlebar: Some(TitlebarOptions {
                    title: Some("Astryx".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.), px(13.))),
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::AstryxApp::new(window, cx)),
        )
        .expect("failed to open window");
        // Closing the window hides Astryx instead: the connection (and TUN)
        // keeps running, the tray stays, and Open brings the window back.
        // Quitting (tray or ⌘Q) is what ends the connection.
        window
            .update(cx, |_, window, cx| {
                window.on_window_should_close(cx, |_, cx| {
                    cx.hide();
                    false
                });
            })
            .ok();
        cx.activate(true);
    });
}
