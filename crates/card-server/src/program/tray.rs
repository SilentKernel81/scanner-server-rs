//! The desktop program's one tray icon (the station beside it runs without its own): Open,
//! Camera settings, the station's state, Restart and Quit. A desktop without a tray (no
//! StatusNotifier host) runs without one: Quit is then on the page (Admin > Program), or
//! `card-server --app --quit`.

use super::{open_url, Action, Program};
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Handle, Icon, Tray, TrayMethods};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

struct ProgramTray {
    url: String,
    station_setup_url: Option<String>,
    station: Arc<Mutex<super::station::Status>>,
    action: watch::Sender<Action>,
}

fn icon() -> Icon {
    // A card in a dark rounded square, with a green dot (as the station's)
    const S: i32 = 32;
    let mut data = vec![0u8; (S * S * 4) as usize];
    let mut px = |x: i32, y: i32, (r, g, b): (u8, u8, u8)| {
        let i = ((y * S + x) * 4) as usize;
        data[i..i + 4].copy_from_slice(&[255, r, g, b]);
    };
    for y in 2..30 {
        for x in 2..30 {
            let (dx, dy) = ((x - 16i32).abs(), (y - 16i32).abs());
            if !(dx > 10 && dy > 10 && (dx - 10).pow(2) + (dy - 10).pow(2) > 16) {
                px(x, y, (30, 41, 59));
            }
        }
    }
    for y in 6..26 {
        for x in 10..23 {
            if x == 10 || x == 22 || y == 6 || y == 25 {
                px(x, y, (226, 232, 240));
            }
        }
    }
    for y in 17..23i32 {
        for x in 13..20i32 {
            if (x - 16).pow(2) + (y - 20).pow(2) <= 6 {
                px(x, y, (16, 185, 129));
            }
        }
    }
    Icon { width: S, height: S, data }
}

impl Tray for ProgramTray {
    fn id(&self) -> String {
        "card-scanner".into()
    }
    fn title(&self) -> String {
        "Card Scanner".into()
    }
    fn icon_name(&self) -> String {
        "camera-web".into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![icon()]
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        open_url(&self.url);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items: Vec<MenuItem<Self>> = vec![StandardItem {
            label: "Open Card Scanner".into(),
            activate: Box::new(|this: &mut Self| open_url(&this.url)),
            ..Default::default()
        }
        .into()];
        if self.station_setup_url.is_some() {
            items.push(
                StandardItem {
                    label: "Camera Settings".into(),
                    activate: Box::new(|this: &mut Self| {
                        if let Some(u) = &this.station_setup_url {
                            open_url(u);
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(
            StandardItem {
                label: self.station.lock().unwrap().short(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Restart".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.action.send(Action::Restart);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.action.send(Action::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub struct TrayGuard {
    handle: Handle<ProgramTray>,
    refresh: tokio::task::JoinHandle<()>,
}

impl TrayGuard {
    pub async fn shutdown(self) {
        self.refresh.abort();
        self.handle.shutdown().await;
    }
}

/// The tray icon, or `None` on a desktop without a tray.
pub async fn start(program: &Program) -> Option<TrayGuard> {
    let tray = ProgramTray {
        url: program.url.clone(),
        station_setup_url: program.station_setup_url.clone(),
        station: program.station.clone(),
        action: program.sender(),
    };
    let station = program.station.clone();
    match tray.spawn().await {
        Ok(handle) => {
            tracing::info!("Tray icon shown");
            // The station's line follows its state
            let h = handle.clone();
            let refresh = tokio::spawn(async move {
                let mut shown = String::new();
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let now = station.lock().unwrap().short();
                    if now != shown {
                        shown = now;
                        h.update(|_| {}).await;
                    }
                }
            });
            Some(TrayGuard { handle, refresh })
        }
        Err(e) => {
            tracing::info!("No tray on this desktop ({e}): Quit is under Admin > Program, or `card-server --app --quit`");
            None
        }
    }
}
