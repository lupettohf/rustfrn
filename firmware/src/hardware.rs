//! Radio module, sound and lights of the board.
//!
//! Both analogue converters are fed by the same part of the chip, so sound goes
//! in one direction at a time. That is all a radio needs.
use crate::texts;
use esp_idf_svc::sys::*;
use frn_board::{
    audio::{Block, RateMeter, Resampler, BLOCK},
    board::{self, Band, Board, Pin},
    gateway::{Hardware, Light},
    radio::{self, Line, Setup},
    settings::{Key, Settings},
};
use std::{
    ptr::null_mut,
    sync::atomic::{AtomicU32, AtomicU8, Ordering::Relaxed},
    time::{Duration, Instant},
};

const RATE: u32 = 32_000;
/// Bytes the converter hands over at once: 4 ms.
const PART: usize = 256;
const UART: uart_port_t = 2;

pub fn ms() -> u32 {
    (unsafe { esp_timer_get_time() } / 1000) as u32
}
fn wait(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

// ---- pins

fn output(pin: u8, high: bool) {
    // The level first, so that the pin never shows the wrong one.
    unsafe {
        gpio_reset_pin(pin.into());
        gpio_set_level(pin.into(), high.into());
        gpio_set_direction(pin.into(), gpio_mode_t_GPIO_MODE_OUTPUT);
        gpio_set_level(pin.into(), high.into());
    }
}
fn set(pin: u8, high: bool) {
    unsafe { gpio_set_level(pin.into(), high.into()) };
}
fn input(pin: u8, pull: gpio_pull_mode_t) {
    unsafe {
        gpio_reset_pin(pin.into());
        gpio_set_direction(pin.into(), gpio_mode_t_GPIO_MODE_INPUT);
        if pin < 34 {
            gpio_set_pull_mode(pin.into(), pull);
        }
    }
}
fn read(pin: u8) -> bool {
    unsafe { gpio_get_level(pin.into()) != 0 }
}

fn feel(pin: u8) -> Pin {
    let pulled = |pull| {
        input(pin, pull);
        wait(3);
        read(pin)
    };
    let p = Pin::from_pulls(pulled(gpio_pull_mode_t_GPIO_PULLUP_ONLY), pulled(gpio_pull_mode_t_GPIO_PULLDOWN_ONLY));
    input(pin, gpio_pull_mode_t_GPIO_FLOATING);
    p
}

/// Finds out which board this is, without a description from the factory.
pub fn detect() -> Board {
    // These two are the same on every board.
    output(18, true);
    output(19, true);
    wait(500);
    input(36, gpio_pull_mode_t_GPIO_FLOATING);
    input(39, gpio_pull_mode_t_GPIO_FLOATING);
    let (sq32, sq4) = (feel(32), feel(4));
    board::detect(sq32, sq4, read(39), read(36))
}

/// The BOOT button, once held for five seconds.
#[derive(Default)]
pub struct Button {
    /// When it was last seen released. A pin that has been low from the
    /// beginning is not somebody pressing.
    up: Option<Instant>,
}
impl Button {
    pub fn new() -> Self {
        input(0, gpio_pull_mode_t_GPIO_PULLUP_ONLY);
        Self::default()
    }
    pub fn held(&mut self) -> bool {
        if read(0) {
            self.up = Some(Instant::now());
        }
        self.up.is_some_and(|t| t.elapsed() > Duration::from_secs(5))
    }
}

// ---- guard of the transmitter

/// The pin on all boards known so far.
static PTT_PIN: AtomicU8 = AtomicU8::new(18);
/// Keeps the pin over a restart, for boards described otherwise.
#[link_section = ".rtc_noinit"]
static LAST_PIN: AtomicU32 = AtomicU32::new(0);
const MARK: u32 = 0x4652_4E00;

/// The very first thing after the start. The pins keep their level when the
/// program restarts or crashes.
pub fn start_silent() {
    let last = LAST_PIN.load(Relaxed);
    if last & !0xFF == MARK && last & 0xFF < 34 {
        PTT_PIN.store(last as u8, Relaxed);
        output(last as u8, true);
    } else {
        output(18, true);
    }
    unsafe { esp_register_shutdown_handler(Some(shutdown)) };
}
unsafe extern "C" fn shutdown() {
    transmitter_off();
}

extern "C" {
    fn __real_esp_panic_handler(info: *mut core::ffi::c_void);
}
/// The linker puts this before the crash handler of ESP-IDF. Whatever has
/// happened, flash memory may be out of reach: only registers are used.
#[no_mangle]
#[link_section = ".iram1.ptt"]
unsafe extern "C" fn __wrap_esp_panic_handler(info: *mut core::ffi::c_void) {
    // GPIO_OUT_W1TS and GPIO_OUT1_W1TS set the pins given as bits.
    const SET: *mut u32 = 0x3FF4_4008 as *mut u32;
    const SET_HIGH: *mut u32 = 0x3FF4_4014 as *mut u32;
    // SAFETY: the registers exist on every ESP32, and writing them changes
    // only the pin whose bit is set.
    unsafe {
        let pin = u32::from(PTT_PIN.as_ptr().read_volatile());
        let set = if pin < 32 { SET } else { SET_HIGH };
        set.write_volatile(1 << (pin & 31));
        __real_esp_panic_handler(info)
    }
}
/// Since when the transmitter is on; 0 while it is off.
static ON_SINCE: AtomicU32 = AtomicU32::new(0);
static LONGEST: AtomicU32 = AtomicU32::new(200_000);
static ALIVE: AtomicU32 = AtomicU32::new(0);

/// Runs in a task of its own. Whatever happens to the rest of the program, the
/// transmitter does not stay on.
unsafe extern "C" fn guard(_: *mut core::ffi::c_void) {
    let on = ON_SINCE.load(Relaxed);
    if on != 0 && (ms().wrapping_sub(on) > LONGEST.load(Relaxed) || !alive()) {
        transmitter_off();
    }
}
pub fn transmitter_off() {
    set(PTT_PIN.load(Relaxed), true);
}
/// Tells the watchdogs that the voice is being worked on.
fn beat() {
    ALIVE.store(ms(), Relaxed);
    // SAFETY: both only look at the thread that calls. The radio is also asked
    // from the main thread at the start, which nobody watches.
    unsafe {
        if esp_task_wdt_status(core::ptr::null_mut()) == ESP_OK {
            esp_task_wdt_reset();
        }
    }
}
/// The voice is being worked on.
pub fn alive() -> bool {
    ms().wrapping_sub(ALIVE.load(Relaxed)) < 1500
}

// ---- the radio module

struct Uart;
impl Uart {
    fn open(b: &Board) -> Result<Self, EspError> {
        let c = uart_config_t {
            baud_rate: 9600,
            data_bits: uart_word_length_t_UART_DATA_8_BITS,
            parity: uart_parity_t_UART_PARITY_DISABLE,
            stop_bits: uart_stop_bits_t_UART_STOP_BITS_1,
            flow_ctrl: uart_hw_flowcontrol_t_UART_HW_FLOWCTRL_DISABLE,
            ..Default::default()
        };
        unsafe {
            esp!(uart_driver_install(UART, 512, 0, 0, null_mut(), 0))?;
            esp!(uart_param_config(UART, &c))?;
            esp!(uart_set_pin(UART, b.tx.into(), b.rx.into(), -1, -1))?;
        }
        Ok(Self)
    }
}
impl Line for Uart {
    fn send(&mut self, text: &str) {
        unsafe { uart_write_bytes(UART, text.as_ptr().cast(), text.len()) };
    }
    fn receive(&mut self, wait: Duration) -> Option<String> {
        let end = Instant::now() + wait;
        let mut l = Vec::new();
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
            let mut c = 0u8;
            beat();
            // SAFETY: there is room for the one byte.
            let n = unsafe { uart_read_bytes(UART, (&raw mut c).cast(), 1, left * configTICK_RATE_HZ / 1000) };
            match c {
                _ if n < 1 => return None,
                b'\n' => return Some(String::from_utf8_lossy(&l).into_owned()),
                c if l.len() < 80 => l.push(c),
                _ => {}
            }
        }
    }
}

// ---- lights

struct Pixel {
    channel: rmt_channel_handle_t,
    encoder: rmt_encoder_handle_t,
    data: &'static mut [u8; 3],
}
impl Pixel {
    fn open(pin: u8) -> Result<Self, EspError> {
        let mut p = Self { channel: null_mut(), encoder: null_mut(), data: Box::leak(Box::default()) };
        // Ten steps are one microsecond.
        let c = rmt_tx_channel_config_t {
            gpio_num: pin.into(),
            clk_src: soc_periph_rmt_clk_src_t_RMT_CLK_SRC_DEFAULT,
            resolution_hz: 10_000_000,
            mem_block_symbols: 64,
            trans_queue_depth: 1,
            ..Default::default()
        };
        // A bit is a long or a short pulse.
        let bit = |high: u32, low: u32| rmt_symbol_word_t { val: high | 1 << 15 | low << 16 };
        let mut e = rmt_bytes_encoder_config_t { bit0: bit(3, 9), bit1: bit(9, 3), ..Default::default() };
        e.flags.set_msb_first(1);
        unsafe {
            esp!(rmt_new_tx_channel(&c, &mut p.channel))?;
            esp!(rmt_new_bytes_encoder(&e, &mut p.encoder))?;
            esp!(rmt_enable(p.channel))?;
        }
        Ok(p)
    }
    /// False when the light does not work. It must not keep the voice waiting.
    fn show(&mut self, [r, g, b]: [u8; 3]) -> bool {
        *self.data = [g, r, b];
        let mut c = rmt_transmit_config_t::default();
        c.flags.set_queue_nonblocking(1);
        // SAFETY: the data stays in place until the light has it: it is only
        // changed after a transfer has ended, and never freed.
        unsafe {
            rmt_transmit(self.channel, self.encoder, self.data.as_ptr().cast(), self.data.len(), &c) == ESP_OK
                && rmt_tx_wait_all_done(self.channel, 20) == ESP_OK
        }
    }
}

// ---- sound

enum Sound {
    Off,
    In(adc_continuous_handle_t),
    Out(dac_continuous_handle_t),
}

pub struct Radio {
    board: Board,
    chosen: String,
    factory: Option<i32>,
    line: Option<Uart>,
    band: Option<Band>,
    connected: bool,
    pixel: Option<Pixel>,
    bias: dac_oneshot_handle_t,
    sound: Sound,
    sound_ok: bool,
    retry: Instant,
    meter: RateMeter,
    down: Resampler,
    up: Resampler,
    /// Samples made from a part that was larger than what a block needed.
    rest: Vec<i16>,
    centre: Option<f32>,
    error: f32,
    wide: Vec<u8>,
}


// SAFETY: the handles belong to this radio alone and are not bound to the
// thread that made them.
unsafe impl Send for Radio {}

impl Radio {
    pub fn new(board: Board, chosen: &str, factory: Option<i32>) -> Self {
        output(board.ptt, true);
        PTT_PIN.store(board.ptt, Relaxed);
        LAST_PIN.store(MARK | u32::from(board.ptt), Relaxed);
        input(board.squelch, gpio_pull_mode_t_GPIO_FLOATING);
        output(board.power_on, true);
        if let Some(p) = board.low_power {
            output(p, true);
        }
        if let Some(p) = board.led {
            output(p, false);
        }
        let args = esp_timer_create_args_t { callback: Some(guard), name: c"ptt".as_ptr(), ..Default::default() };
        let mut timer = null_mut();
        unsafe {
            esp_timer_create(&args, &mut timer);
            esp_timer_start_periodic(timer, 250_000);
        }
        let mut bias = null_mut();
        if board.bias_mv > 0 {
            // Of the two outputs the one that is not used for the voice.
            let chan_id = if board.audio_out == 25 { dac_channel_t_DAC_CHAN_1 } else { dac_channel_t_DAC_CHAN_0 };
            unsafe { dac_oneshot_new_channel(&dac_oneshot_config_t { chan_id }, &mut bias) };
        }
        let rate = RATE as f32;
        Self {
            line: Uart::open(&board).ok(),
            pixel: board.pixel.and_then(|p| Pixel::open(p).ok()),
            board,
            chosen: chosen.into(),
            factory,
            band: None,
            connected: false,
            bias,
            sound: Sound::Off,
            sound_ok: true,
            retry: Instant::now(),
            meter: RateMeter::new(rate),
            down: Resampler::new(rate, 8000.0, 8),
            up: Resampler::new(8000.0, rate, 6),
            rest: Vec::with_capacity(BLOCK),
            centre: None,
            error: 0.0,
            wide: Vec::with_capacity(BLOCK * 5),
        }
    }

    pub fn band(&self) -> Option<Band> {
        self.band
    }

    /// Finds the module and its band.
    pub fn connect(&mut self) -> bool {
        if let (false, Some(l)) = (self.connected, &mut self.line) {
            self.connected = radio::connect(l);
            let module = if self.connected && self.chosen == "auto" { radio::probe(l) } else { None };
            self.band = board::band(&self.chosen, module, self.factory);
        }
        self.connected
    }

    fn silence(&mut self) {
        unsafe {
            match std::mem::replace(&mut self.sound, Sound::Off) {
                Sound::Off => {}
                Sound::In(h) => {
                    adc_continuous_stop(h);
                    adc_continuous_deinit(h);
                }
                Sound::Out(h) => {
                    dac_continuous_disable(h);
                    dac_continuous_del_channels(h);
                }
            }
        }
        self.rest.clear();
        self.centre = None;
        self.meter.pause();
    }

    fn open_input(&mut self) -> bool {
        self.silence();
        if !self.bias.is_null() {
            // The voltage divider of the chip counts to 255 at 3.3 V.
            let v = u32::from(self.board.bias_mv) * 255 / 3300;
            unsafe { dac_oneshot_output_voltage(self.bias, v.min(255) as u8) };
        }
        let mut h = null_mut();
        let store = adc_continuous_handle_cfg_t { max_store_buf_size: 8192, conv_frame_size: PART as u32, ..Default::default() };
        let mut pattern = adc_digi_pattern_config_t {
            atten: if self.board.wide_input { adc_atten_t_ADC_ATTEN_DB_12 } else { adc_atten_t_ADC_ATTEN_DB_0 } as u8,
            // Pins 36 to 39 are the channels 0 to 3, 32 to 35 the channels 4 to 7.
            channel: if self.board.audio_in >= 36 { self.board.audio_in - 36 } else { self.board.audio_in - 28 },
            unit: adc_unit_t_ADC_UNIT_1 as u8,
            bit_width: 12,
        };
        let c = adc_continuous_config_t {
            pattern_num: 1,
            adc_pattern: &mut pattern,
            sample_freq_hz: RATE,
            conv_mode: adc_digi_convert_mode_t_ADC_CONV_SINGLE_UNIT_1,
            format: adc_digi_output_format_t_ADC_DIGI_OUTPUT_FORMAT_TYPE1,
        };
        unsafe {
            if adc_continuous_new_handle(&store, &mut h) != ESP_OK {
                return false;
            }
            let ok = adc_continuous_config(h, &c) == ESP_OK && adc_continuous_start(h) == ESP_OK;
            if !ok {
                adc_continuous_deinit(h);
                return false;
            }
        }
        self.sound = Sound::In(h);
        true
    }

    fn open_output(&mut self) -> bool {
        self.silence();
        self.error = 0.0;
        let mut h = null_mut();
        let c = dac_continuous_config_t {
            chan_mask: if self.board.audio_out == 25 { dac_channel_mask_t_DAC_CHANNEL_MASK_CH0 } else { dac_channel_mask_t_DAC_CHANNEL_MASK_CH1 },
            // Two bytes for each sample: 20 ms each.
            desc_num: 4,
            buf_size: 1280,
            freq_hz: RATE,
            offset: 0,
            clk_src: soc_periph_dac_digi_clk_src_t_DAC_DIGI_CLK_SRC_DEFAULT,
            chan_mode: dac_continuous_channel_mode_t_DAC_CHANNEL_MODE_SIMUL,
        };
        unsafe {
            if dac_continuous_new_channels(&c, &mut h) != ESP_OK {
                return false;
            }
            if dac_continuous_enable(h) != ESP_OK {
                dac_continuous_del_channels(h);
                return false;
            }
        }
        self.sound = Sound::Out(h);
        true
    }

    /// Without working hardware the steps still take their time, and once a
    /// second it is tried again.
    fn broken(&mut self, open: fn(&mut Self) -> bool) {
        if self.sound_ok {
            eprintln!("{}", texts::NO_SOUND);
        }
        self.sound_ok = false;
        if self.retry.elapsed() > Duration::from_secs(1) {
            self.retry = Instant::now();
            open(self);
        }
        wait(40);
    }
}

impl Hardware for Radio {
    fn configure(&mut self, s: &Settings) -> Result<(), &'static str> {
        beat();
        LONGEST.store((s.number(Key::LimitOut).max(10) as u32 + 20) * 1000, Relaxed);
        if !self.connect() {
            return Err(texts::NO_MODULE);
        }
        beat();
        if let Some(p) = self.board.low_power {
            set(p, !s.on(Key::HighPower));
        }
        let setup = Setup {
            channel: s.channel(),
            volume: match s.number(Key::Volume) {
                0 => self.board.volume,
                v => v as u8,
            },
            emphasis: s.on(Key::Emphasis),
            high_pass: s.on(Key::HighPass),
            low_pass: s.on(Key::LowPass),
        };
        let line = self.line.as_mut().ok_or(texts::NO_MODULE)?;
        let r = radio::apply(line, &setup, self.band);
        beat();
        r
    }

    fn listen(&mut self) {
        self.sound_ok = self.open_input();
    }
    fn talk(&mut self) {
        self.sound_ok = self.open_output();
    }

    fn record(&mut self, b: &mut Block) {
        beat();
        let Sound::In(h) = self.sound else {
            b.fill(0);
            return self.broken(Self::open_input);
        };
        let mut idle = 0;
        while self.rest.len() < BLOCK {
            let (mut raw, mut n) = ([0u8; PART], 0u32);
            let r = unsafe { adc_continuous_read(h, raw.as_mut_ptr(), PART as u32, &mut n, 20) };
            if r == ESP_ERR_TIMEOUT as esp_err_t || n == 0 {
                idle += 1;
                if idle > 5 {
                    // It has stopped.
                    self.silence();
                    b.fill(0);
                    return;
                }
                continue;
            }
            if r != ESP_OK {
                // Samples were lost, so they cannot be counted.
                self.meter.pause();
            }
            let n = n as usize / 2;
            if self.meter.add(n, unsafe { esp_timer_get_time() } as u64) {
                self.down.set_rates(self.meter.rate(), 8000.0);
            }
            let value = |i: usize| f32::from(u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]]) & 0xFFF);
            let mean = (0..n).map(value).sum::<f32>() / n as f32;
            let centre = self.centre.map_or(mean, |c| c + (mean - c) * 0.02);
            self.centre = Some(centre);
            let rest = &mut self.rest;
            // The chip delivers every two samples in the wrong order.
            self.down.run((0..n).map(|i| (value(i ^ 1) - centre) * 16.0), |v| rest.push(v as i16));
        }
        b.copy_from_slice(&self.rest[..BLOCK]);
        self.rest.drain(..BLOCK);
        self.sound_ok = true;
    }

    fn play(&mut self, b: &Block) {
        beat();
        let Sound::Out(h) = self.sound else {
            return self.broken(Self::open_output);
        };
        self.wide.clear();
        let (wide, error) = (&mut self.wide, &mut self.error);
        self.up.run(b.iter().map(|v| f32::from(*v)), |v| {
            // Only 8 bits: the rounding error goes into the next sample, which
            // moves the noise up to where nobody hears it.
            let want = v / 256.0 + 128.0 + *error;
            let out = want.round().clamp(0.0, 255.0);
            *error = (want - out).clamp(-1.0, 1.0);
            wide.push(out as u8);
        });
        let mut done = 0;
        let r = unsafe { dac_continuous_write(h, self.wide.as_mut_ptr(), self.wide.len(), &mut done, 200) };
        if r != ESP_OK {
            self.silence();
        }
        self.sound_ok = true;
    }

    fn squelch_open(&mut self) -> bool {
        !read(self.board.squelch)
    }

    fn ptt(&mut self, on: bool) {
        beat();
        ON_SINCE.store(if on { ms().max(1) } else { 0 }, Relaxed);
        set(self.board.ptt, !on);
    }

    fn light(&mut self, l: Light) {
        if let Some(p) = self.board.led {
            set(p, matches!(l, Light::Receiving | Light::Sending));
        }
        if let Some(p) = &mut self.pixel {
            let works = p.show(match l {
                Light::Offline => [0, 0, 24],
                Light::Ready => [0, 6, 0],
                Light::Receiving => [0, 60, 0],
                Light::Sending => [60, 0, 0],
                Light::Trouble => [40, 20, 0],
            });
            if !works {
                self.pixel = None;
            }
        }
    }
}
