//! Tray icon: switch the effect on or off, or quit. Windows and Linux.
#[cfg(any(windows, target_os = "linux"))]
use plate_reverb::standalone;

#[cfg(any(windows, target_os = "linux"))]
const SIZE: i32 = 32;

/// A gold ring, as RGBA pixels.
#[cfg(any(windows, target_os = "linux"))]
fn pixels() -> Vec<u8> {
    (0..SIZE * SIZE)
        .flat_map(|i| {
            let (x, y) = ((i % SIZE - SIZE / 2) as f32 + 0.5, (i / SIZE - SIZE / 2) as f32 + 0.5);
            let r = x.hypot(y);
            if (8.0..14.0).contains(&r) { [0xc4, 0xa0, 0x52, 0xff] } else { [0; 4] }
        })
        .collect()
}

#[cfg(any(windows, target_os = "linux"))]
fn quit() {
    crate::stop();
    std::process::exit(0);
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ksni::blocking::{Handle, TrayMethods};
    use std::sync::Mutex;

    struct Icon;

    impl ksni::Tray for Icon {
        fn id(&self) -> String {
            "plate-reverb".into()
        }
        fn title(&self) -> String {
            "Plate Reverb".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let mut data = pixels();
            for p in data.chunks_exact_mut(4) {
                p.rotate_right(1); // RGBA to ARGB
            }
            vec![ksni::Icon { width: SIZE, height: SIZE, data }]
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            vec![
                StandardItem {
                    label: "Turn effect on / off".into(),
                    activate: Box::new(|_, _| standalone::toggle_power()),
                    ..Default::default()
                }
                .into(),
                StandardItem { label: "Quit".into(), activate: Box::new(|_, _| quit()), ..Default::default() }.into(),
            ]
        }
    }

    static HANDLE: Mutex<Option<Handle<Icon>>> = Mutex::new(None);

    pub fn set(on: bool) {
        let Ok(mut handle) = HANDLE.lock() else { return };
        if !on {
            if let Some(h) = handle.take() {
                let _ = h.shutdown();
            }
        } else if handle.is_none() {
            match Icon.spawn() {
                Ok(h) => *handle = Some(h),
                Err(e) => eprintln!("Plate Reverb: no tray: {e}"),
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{TrayIcon, TrayIconBuilder};

    thread_local!(static ICON: RefCell<Option<TrayIcon>> = const { RefCell::new(None) });

    fn create() -> Option<TrayIcon> {
        let menu = Menu::new();
        menu.append(&MenuItem::with_id("power", "Turn effect on / off", true, None)).ok()?;
        menu.append(&MenuItem::with_id("quit", "Quit", true, None)).ok()?;
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| match e.id.0.as_str() {
            "power" => standalone::toggle_power(),
            "quit" => quit(),
            _ => {}
        })));
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Plate Reverb")
            .with_icon(tray_icon::Icon::from_rgba(pixels(), SIZE as u32, SIZE as u32).ok()?)
            .build()
            .ok()
    }

    pub fn set(on: bool) {
        ICON.with(|icon| {
            let mut icon = icon.borrow_mut();
            if !on {
                *icon = None;
            } else if icon.is_none() {
                *icon = create();
            }
        });
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    pub fn set(_: bool) {}
}

pub use imp::set;
