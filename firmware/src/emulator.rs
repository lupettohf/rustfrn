//! The network card of the emulator in the place of Wi-Fi. Only for tests.
use esp_idf_svc::{
    eth::{EspEth, EthConfiguration, EthDriver, OpenEth},
    eventloop::EspSystemEventLoop,
    hal::modem::Modem,
    hal::mac::MAC,
    sys::*,
};
use frn_board::settings::{Key, Settings};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    time::Duration,
};

pub struct Network {
    eth: Mutex<EspEth<'static, OpenEth>>,
    pub setup: bool,
    pub up: AtomicBool,
}
impl Network {
    pub fn new(_: Modem<'static>, s: &Settings) -> Result<Self, EspError> {
        // SAFETY: nobody else uses the network card.
        let mac = unsafe { MAC::steal() };
        let mut eth = EspEth::wrap(EthDriver::new_openeth(mac, &EthConfiguration::default(), EspSystemEventLoop::take()?)?)?;
        eth.start()?;
        Ok(Self { eth: Mutex::new(eth), setup: s.text(Key::PageHash).is_empty(), up: AtomicBool::new(false) })
    }
    pub fn run(&self) {
        let mut ticks = 0;
        loop {
            let up = !self.address().is_empty();
            if up != self.up.swap(up, Relaxed) {
                println!("Network: {}", self.address());
            }
            ticks += 1;
            if ticks % 50 == 0 {
                stacks();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    pub fn address(&self) -> String {
        let ip = self.eth.lock().unwrap().netif().get_ip_info().map(|i| i.ip);
        ip.ok().filter(|i| !i.is_unspecified()).map(|i| i.to_string()).unwrap_or_default()
    }
    pub fn setup_net(&self) -> Option<[u8; 3]> {
        self.setup.then_some([10, 0, 2])
    }
    pub fn joined(&self) -> Option<(String, i32)> {
        Some(("Emulator".into(), -50))
    }
    pub fn scan(&self) -> Vec<(String, i32)> {
        vec![("Emulator".into(), -50)]
    }
}

/// Prints how many bytes of its stack each thread has never used.
fn stacks() {
    let mut l = vec![TaskStatus_t::default(); 40];
    let n = unsafe { uxTaskGetSystemState(l.as_mut_ptr(), l.len() as u32, core::ptr::null_mut()) };
    for t in &l[..n as usize] {
        let name = unsafe { core::ffi::CStr::from_ptr(t.pcTaskName) };
        print!("{}:{} ", name.to_string_lossy(), t.usStackHighWaterMark);
    }
    println!();
}
