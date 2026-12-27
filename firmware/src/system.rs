//! Settings in flash memory, new programs and what the page shows of the board.
use crate::{hardware, network::Network, texts};
use esp_idf_svc::{
    nvs::{EspDefaultNvs, EspDefaultNvsPartition, EspNvs},
    sys::*,
};
use frn_board::{
    app::{Info, System},
    board::{self, Band, Board},
};
use std::{
    io::Read,
    ptr::null_mut,
    sync::{Arc, Mutex},
    time::Duration,
};

pub struct Store(EspDefaultNvs);

impl Store {
    pub fn open(p: EspDefaultNvsPartition) -> Result<Self, EspError> {
        Ok(Self(EspNvs::new(p, "frn", true)?))
    }
    pub fn load(&self) -> String {
        let mut b = vec![0; frn_board::settings::MAX_SIZE + 100];
        let text = self.0.get_blob("settings", &mut b).ok().flatten();
        text.map(|t| String::from_utf8_lossy(t).into_owned()).unwrap_or_default()
    }
    pub fn save(&self, text: &str) -> Result<(), &'static str> {
        self.0.set_blob("settings", text.as_bytes()).map_err(|_| texts::NOT_SAVED)
    }
}

/// What the factory, or the original firmware, wrote about the board, and which
/// radio module it has.
pub fn factory(p: EspDefaultNvsPartition) -> (Option<Board>, Option<i32>) {
    let Ok(n) = EspNvs::new(p, "hwconfig", false) else { return (None, None) };
    let number = |k: &str| {
        let i = n.get_i8(k).ok().flatten().map(i32::from);
        i.or_else(|| n.get_u8(k).ok().flatten().map(i32::from))
    };
    let text = |k: &str| {
        let mut b = [0; 16];
        n.get_str(k, &mut b).ok().flatten().map(str::to_owned)
    };
    (board::described(number, text), number("RF_MODULE_TYPE"))
}

pub struct Esp {
    pub store: Mutex<Store>,
    pub network: Arc<Network>,
    pub board: &'static str,
    pub band: Arc<Mutex<Option<Band>>>,
}

pub fn restart_soon() {
    let go = || {
        std::thread::sleep(Duration::from_millis(800));
        hardware::transmitter_off();
        unsafe { esp_restart() };
    };
    if frn_board::frn::thread("restart", 3072, go).is_err() {
        go();
    }
}

fn fill(data: &mut dyn Read, b: &mut [u8]) -> Result<(), &'static str> {
    data.read_exact(b).map_err(|_| texts::INCOMPLETE)
}

/// The beginning of a program: general header, first segment, description.
const HEAD: usize = 24 + 8 + size_of::<esp_app_desc_t>();

/// It is made for this chip and is this program, in whatever version. The
/// checksum over everything is verified at the end.
fn ours(head: &[u8]) -> bool {
    let own = env!("CARGO_PKG_NAME").as_bytes();
    let name = &head[32 + 48..32 + 80];
    head[0] == 0xE9
        && head[12..14] == [0, 0]
        && head[32..36] == ESP_APP_DESC_MAGIC_WORD.to_le_bytes()
        && name.starts_with(own)
        && name[own.len()] == 0
}

fn install(size: usize, data: &mut dyn Read) -> Result<(), &'static str> {
    if size < HEAD {
        return Err(texts::BAD_FILE);
    }
    let mut b = vec![0; 4096];
    fill(data, &mut b[..HEAD])?;
    if !ours(&b[..HEAD]) {
        return Err(texts::BAD_FILE);
    }
    unsafe {
        let part = esp_ota_get_next_update_partition(core::ptr::null());
        if part.is_null() || size > (*part).size as usize {
            return Err(texts::NO_SPACE);
        }
        let mut h = 0;
        if esp_ota_begin(part, OTA_WITH_SEQUENTIAL_WRITES as usize, &mut h) != ESP_OK {
            return Err(texts::NO_SPACE);
        }
        let mut write = || {
            let (mut n, mut left) = (HEAD, size - HEAD);
            loop {
                if esp_ota_write(h, b.as_ptr().cast(), n) != ESP_OK {
                    return Err(texts::NO_SPACE);
                }
                if left == 0 {
                    return Ok(());
                }
                n = left.min(b.len());
                fill(data, &mut b[..n])?;
                left -= n;
            }
        };
        if let Err(e) = write() {
            esp_ota_abort(h);
            return Err(e);
        }
        if esp_ota_end(h) != ESP_OK || esp_ota_set_boot_partition(part) != ESP_OK {
            return Err(texts::BAD_FILE);
        }
    }
    Ok(())
}

impl System for Esp {
    fn save(&self, text: &str) -> Result<(), &'static str> {
        self.store.lock().unwrap_or_else(|e| e.into_inner()).save(text)
    }
    fn restart(&self) {
        restart_soon();
    }
    fn random(&self, b: &mut [u8]) {
        // SAFETY: fills exactly the given bytes. Wi-Fi is on, which feeds the
        // generator with real noise.
        unsafe { esp_fill_random(b.as_mut_ptr().cast(), b.len()) };
    }
    fn info(&self) -> Info {
        let (wifi, signal) = self.network.joined().unwrap_or_default();
        let band = *self.band.lock().unwrap_or_else(|e| e.into_inner());
        Info {
            version: env!("CARGO_PKG_VERSION"),
            board: self.board.into(),
            band: match band {
                Some(Band::Vhf) => "vhf",
                Some(Band::Uhf) => "uhf",
                None => "",
            },
            address: self.network.address(),
            wifi,
            signal,
            uptime: unsafe { esp_timer_get_time() } as u64 / 1_000_000,
            memory: unsafe { esp_get_free_heap_size() },
            setup_net: self.network.setup_net(),
        }
    }
    fn scan(&self) -> Vec<(String, i32)> {
        self.network.scan()
    }
    fn update(&self, size: usize, data: &mut dyn Read) -> Result<(), &'static str> {
        install(size, data)
    }
}

/// A new program has proven itself; the old one is no longer needed.
pub fn confirm_program() {
    unsafe {
        let mut state = 0;
        if esp_ota_get_state_partition(esp_ota_get_running_partition(), &mut state) == ESP_OK
            && state == esp_ota_img_states_t_ESP_OTA_IMG_PENDING_VERIFY
        {
            esp_ota_mark_app_valid_cancel_rollback();
        }
    }
}

pub fn watch_this_thread() {
    unsafe { esp_task_wdt_add(null_mut()) };
}
