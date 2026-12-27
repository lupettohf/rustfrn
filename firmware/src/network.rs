//! Wi-Fi: one of the known networks, or a network of our own for the setup.
use esp_idf_svc::{
    eventloop::EspSystemEventLoop,
    hal::modem::Modem,
    sys::*,
    wifi::{AccessPointConfiguration, AuthMethod, ClientConfiguration, Configuration, EspWifi, PowerSaveMode},
};
use frn_board::settings::{Key, Settings};
use std::{
    ffi::CString,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::{Duration, Instant},
};

pub struct Network {
    wifi: Mutex<EspWifi<'static>>,
    known: Vec<(String, String)>,
    pub setup: bool,
    pub up: AtomicBool,
}

/// How long one network may take until the next one gets its turn.
const PATIENCE: Duration = Duration::from_secs(20);

fn client(name: &str, password: &str) -> Option<ClientConfiguration> {
    Some(ClientConfiguration {
        ssid: name.try_into().ok()?,
        password: password.try_into().ok()?,
        // Nobody can take the place of a protected network with an open one.
        auth_method: if password.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        ..Default::default()
    })
}

impl Network {
    pub fn new(modem: Modem<'static>, s: &Settings) -> Result<Self, EspError> {
        let known: Vec<_> = [(Key::Wifi1, Key::WifiPass1), (Key::Wifi2, Key::WifiPass2), (Key::Wifi3, Key::WifiPass3)]
            .iter()
            .map(|(n, p)| (s.text(*n).to_owned(), s.text(*p).to_owned()))
            .filter(|n| !n.0.is_empty())
            .collect();
        // Without a password for the page, everybody in the network could take
        // the board over. So it stays by itself until there is one.
        let setup = known.is_empty() || s.text(Key::PageHash).is_empty();
        let mut wifi = EspWifi::new(modem, EspSystemEventLoop::take()?, None)?;
        // The names and passwords are in our own settings already.
        esp!(unsafe { esp_wifi_set_storage(wifi_storage_t_WIFI_STORAGE_RAM) })?;
        let name = CString::new(s.text(Key::Name)).unwrap_or_default();
        unsafe {
            esp_netif_set_hostname(esp_idf_svc::handle::RawHandle::handle(wifi.sta_netif()), name.as_ptr());
        }
        let none = ClientConfiguration { auth_method: AuthMethod::None, ..Default::default() };
        let c = if setup {
            let mut mac = [0u8; 6];
            unsafe { esp_read_mac(mac.as_mut_ptr(), esp_mac_type_t_ESP_MAC_WIFI_SOFTAP) };
            let ssid = format!("FRN-Setup-{:02X}{:02X}", mac[4], mac[5]);
            println!("Setup: connect to the Wi-Fi network {ssid}");
            let ap = AccessPointConfiguration {
                ssid: ssid.as_str().try_into().unwrap_or_default(),
                auth_method: AuthMethod::None,
                channel: 6,
                max_connections: 2,
                ..Default::default()
            };
            // The client part only looks for networks.
            Configuration::Mixed(none, ap)
        } else {
            Configuration::Client(none)
        };
        wifi.set_configuration(&c)?;
        wifi.start()?;
        // Sleeping between the beacons would delay the voice.
        wifi.driver_mut().set_power_save(PowerSaveMode::None)?;
        unsafe {
            if mdns_init() == ESP_OK {
                mdns_hostname_set(name.as_ptr());
                mdns_service_add(core::ptr::null(), c"_http".as_ptr(), c"_tcp".as_ptr(), 80, core::ptr::null_mut(), 0);
            }
        }
        Ok(Self { wifi: Mutex::new(wifi), known, setup, up: AtomicBool::new(setup) })
    }

    fn wifi(&self) -> std::sync::MutexGuard<'_, EspWifi<'static>> {
        self.wifi.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stays connected.
    pub fn run(&self) {
        if self.setup {
            return;
        }
        let (mut next, mut since) = (0, None::<Instant>);
        loop {
            let up = self.wifi().sta_netif().is_up().unwrap_or(false);
            if up != self.up.swap(up, Relaxed) {
                println!("Wi-Fi: {}", if up { self.address() } else { "lost".into() });
                // After a loss the same network gets the first turn.
                since = None;
                next = if up { next.max(1) - 1 } else { next };
            }
            if !up && since.is_none_or(|s| s.elapsed() > PATIENCE) {
                let mut w = self.wifi();
                let _ = w.disconnect();
                let (name, password) = &self.known[next % self.known.len()];
                next += 1;
                since = Some(Instant::now());
                if let Some(c) = client(name, password) {
                    if let Err(e) = w.set_configuration(&Configuration::Client(c)).and_then(|()| w.connect()) {
                        println!("Wi-Fi: {e}");
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn address(&self) -> String {
        let w = self.wifi();
        let n = if self.setup { w.ap_netif() } else { w.sta_netif() };
        n.get_ip_info().ok().filter(|i| !i.ip.is_unspecified()).map(|i| i.ip.to_string()).unwrap_or_default()
    }
    pub fn setup_net(&self) -> Option<[u8; 3]> {
        let ip = self.setup.then(|| self.wifi().ap_netif().get_ip_info().ok()).flatten()?.ip.octets();
        Some([ip[0], ip[1], ip[2]])
    }
    /// Name and strength of the network we are in.
    pub fn joined(&self) -> Option<(String, i32)> {
        self.up.load(Relaxed).then(|| self.wifi().driver().get_ap_info().ok()).flatten().map(|a| (a.ssid.as_str().into(), a.signal_strength.into()))
    }
    pub fn scan(&self) -> Vec<(String, i32)> {
        let mut l: Vec<(String, i32)> = Vec::new();
        for a in self.wifi().scan().unwrap_or_default() {
            if !a.ssid.is_empty() && !l.iter().any(|n| n.0 == a.ssid.as_str()) {
                l.push((a.ssid.as_str().into(), a.signal_strength.into()));
            }
        }
        l.sort_by_key(|n| -n.1);
        l.truncate(20);
        l
    }
}
