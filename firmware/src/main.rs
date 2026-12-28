//! FRN on the KV4P HT: the radio joins a room by itself, without a computer.
//! The same program runs on all versions of the board, for VHF and UHF.
mod hardware;
#[cfg_attr(feature = "emulator", path = "emulator.rs")]
mod network;
mod system;
mod texts;

use esp_idf_svc::{
    hal::{cpu::Core, peripherals::Peripherals, task::thread::ThreadSpawnConfiguration},
    nvs::EspDefaultNvsPartition,
};
use frn_board::{
    app::App,
    board,
    frn::thread,
    gateway::Gateway,
    settings::{Key, Settings},
    web::Web,
};
use hardware::Radio;
use network::Network;
use std::{
    net::TcpListener,
    sync::{atomic::Ordering::Relaxed, mpsc::sync_channel, Arc, Mutex},
    time::{Duration, Instant},
};
use system::{Esp, Store};

esp_idf_svc::sys::esp_app_desc!();

type Error = Box<dyn std::error::Error>;

fn main() {
    hardware::start_silent();
    esp_idf_svc::sys::link_patches();
    if let Err(e) = run() {
        println!("{e}");
        hardware::transmitter_off();
        std::thread::sleep(Duration::from_secs(10));
        // Also brings the old program back when a new one does not work.
        unsafe { esp_idf_svc::sys::esp_restart() };
    }
}

fn run() -> Result<(), Error> {
    // The memory holds the factory's description too: never erase it to
    // repair it.
    let nvs = EspDefaultNvsPartition::take_with(false)?;
    let store = Store::open(nvs.clone())?;
    let s = Settings::load(&store.load());

    let (described, module) = system::factory(nvs);
    let b = board::by_name(s.text(Key::Board)).or(described).unwrap_or_else(hardware::detect);
    println!("Board {}", b.name);
    let name = b.name;
    let mut radio = Radio::new(b, s.text(Key::Band), module);
    let band = Arc::new(Mutex::new(None));

    let network = Arc::new(Network::new(Peripherals::take()?.modem, &s)?);
    let esp = Esp { store: Mutex::new(store), network: network.clone(), board: name, band: band.clone() };
    let app = Arc::new(App::new(s, Box::new(esp)));

    let n = network.clone();
    thread("wifi", 5 * 1024, move || n.run())?;
    // During the setup there is no way to a server.
    let (tx, rx) = sync_channel(12);
    if !network.setup {
        let link = app.link.clone();
        thread("frn", 8 * 1024, move || link.run(&tx))?;
    }

    // The voice has one of the two processors for itself, and comes first.
    ThreadSpawnConfiguration { name: Some(c"voice"), stack_size: 12 * 1024, priority: 15, pin_to_core: Some(Core::Core1), ..Default::default() }.set()?;
    let a = app.clone();
    std::thread::Builder::new().stack_size(12 * 1024).spawn(move || {
        system::watch_this_thread();
        radio.connect();
        *band.lock().unwrap_or_else(|e| e.into_inner()) = radio.band();
        let mut g = Gateway::new(a, rx, radio);
        loop {
            g.step();
        }
    })?;
    ThreadSpawnConfiguration::default().set()?;

    let listener = TcpListener::bind("0.0.0.0:80")?;
    let mut web = Web::new(app.clone());
    thread("page", 10 * 1024, move || web.run(&listener))?;

    let start = Instant::now();
    let mut confirmed = false;
    let mut button = hardware::Button::new();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if button.held() {
            println!("The password of the page is deleted");
            app.keep(Key::PageHash, "")?;
            app.restart();
            std::thread::sleep(Duration::from_secs(5));
        }
        if !confirmed && start.elapsed().as_secs() > 30 && hardware::alive() && network.up.load(Relaxed) {
            confirmed = true;
            system::confirm_program();
        }
    }
}
