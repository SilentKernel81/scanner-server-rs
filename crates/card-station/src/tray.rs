use ksni::menu::{MenuItem, StandardItem};
use ksni::{Handle, Icon, Tray, TrayMethods};
use tokio::sync::watch;

struct StationTray {
    setup_url: Option<String>,
    server_url: Option<String>,
    restart_tx: watch::Sender<bool>,
    quit_tx: watch::Sender<bool>,
}

pub fn open_url(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Render a crisp 32x32 ARGB32 camera-card badge icon (matches the station tray aesthetic).
fn render_icon_argb32() -> Icon {
    const S: i32 = 32;
    let mut data = vec![0u8; (S * S * 4) as usize];
    let set_px = |buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: u8| {
        if (0..S).contains(&x) && (0..S).contains(&y) {
            let i = ((y * S + x) * 4) as usize;
            buf[i] = a;
            buf[i + 1] = r;
            buf[i + 2] = g;
            buf[i + 3] = b;
        }
    };
    // Dark slate rounded square background (#1e293b) with emerald accent (#10b981) camera lens
    for y in 2..30i32 {
        for x in 2..30i32 {
            let dx = (x - 16).abs();
            let dy = (y - 16).abs();
            if dx > 10 && dy > 10 && (dx - 10) * (dx - 10) + (dy - 10) * (dy - 10) > 16 {
                continue;
            }
            set_px(&mut data, x, y, 30, 41, 59, 255);
        }
    }
    // White card outline inside
    for y in 7..25 {
        for x in 9..23 {
            let border = x == 9 || x == 22 || y == 7 || y == 24;
            if border {
                set_px(&mut data, x, y, 226, 232, 240, 255);
            }
        }
    }
    // Emerald lens dot in center
    for y in 12..20 {
        for x in 12..20 {
            let d2 = (x - 16) * (x - 16) + (y - 16) * (y - 16);
            if d2 <= 12 {
                set_px(&mut data, x, y, 16, 185, 129, 255);
            }
        }
    }
    Icon {
        width: S,
        height: S,
        data,
    }
}

impl Tray for StationTray {
    fn id(&self) -> String {
        "card-scanner-station".to_string()
    }

    fn title(&self) -> String {
        "Card Scanner Station".to_string()
    }

    fn icon_name(&self) -> String {
        "camera-web".to_string()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        vec![render_icon_argb32()]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        if let Some(ref url) = self.setup_url {
            open_url(url);
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut items = Vec::new();
        if let Some(ref url) = self.setup_url {
            let u = url.clone();
            items.push(
                StandardItem {
                    label: "Open Setup Page".into(),
                    activate: Box::new(move |_| open_url(&u)),
                    ..Default::default()
                }
                .into(),
            );
        }
        if let Some(ref url) = self.server_url {
            if !url.is_empty() {
                let u = url.clone();
                items.push(
                    StandardItem {
                        label: "Open Server".into(),
                        activate: Box::new(move |_| open_url(&u)),
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Restart".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.restart_tx.send(true);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|this: &mut Self| {
                    let _ = this.quit_tx.send(true);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

pub struct TrayGuard {
    handle: Handle<StationTray>,
}

impl TrayGuard {
    pub async fn shutdown(self) {
        self.handle.shutdown().await;
    }
}

pub async fn start_tray(
    setup_port: u16,
    server_url: String,
    restart_tx: watch::Sender<bool>,
    quit_tx: watch::Sender<bool>,
) -> Option<TrayGuard> {
    let tray = StationTray {
        setup_url: if setup_port > 0 {
            Some(format!("http://127.0.0.1:{setup_port}"))
        } else {
            None
        },
        server_url: if server_url.is_empty() {
            None
        } else {
            Some(server_url)
        },
        restart_tx,
        quit_tx,
    };
    match tray.spawn().await {
        Ok(handle) => {
            tracing::info!("System tray icon active");
            Some(TrayGuard { handle })
        }
        Err(e) => {
            tracing::debug!("System tray unavailable ({e}) - running headless");
            None
        }
    }
}
