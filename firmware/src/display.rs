//! QSPI display pipeline.
//!
//! Every frame is split into bands. Both CPU cores pull bands from a shared
//! counter, rasterise into DMA-capable internal SRAM and queue the transfer.
//! SPI runs in the background, so transfer time costs no CPU.

use crate::st77916::INIT;
use anyhow::Result;
use esp_idf_svc::sys::*;
use knob_ui::orb::LOW_LEN;
use knob_ui::raster::{band_span, render_band, reverse, Frame, Scratch, BAND, BANDS, W};
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const PIN_BL: i32 = 47;
const PIN_RST: i32 = 21;
const PIN_CS: i32 = 14;
const PIN_SCK: i32 = 13;
const PIN_D: [i32; 4] = [15, 16, 17, 18];
const CLOCK_HZ: i32 = 80_000_000;
const SLOTS: usize = 3;
const RUN: usize = 3;
const SLOT_BYTES: usize = W * BAND * 2;

/// Zeroed slice in internal RAM.
pub fn internal<T: Copy>(n: usize, dma: bool) -> Box<[T]> {
    unsafe {
        let caps = MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT | if dma { MALLOC_CAP_DMA } else { 0 };
        let p = heap_caps_aligned_calloc(16, n, std::mem::size_of::<T>(), caps) as *mut T;
        assert!(!p.is_null(), "out of internal RAM");
        Vec::from_raw_parts(p, n, n).into_boxed_slice()
    }
}

struct Slot {
    buf: *mut u16,
    t: [spi_transaction_t; 3],
}

struct Queue {
    dev: spi_device_handle_t,
    slots: Box<[Slot]>,
    free: Vec<usize>,
}
unsafe impl Send for Queue {}

impl Queue {
    fn cmd(&self, c: u8, data: &[u8]) -> Result<()> {
        unsafe {
            let mut t: spi_transaction_t = std::mem::zeroed();
            t.cmd = 0x02;
            t.addr = (c as u64) << 8;
            t.length = data.len() * 8;
            if !data.is_empty() {
                t.__bindgen_anon_1.tx_buffer = data.as_ptr() as *const c_void;
            }
            esp!(spi_device_polling_transmit(self.dev, &mut t))?;
        }
        Ok(())
    }
    fn take(&mut self) -> usize {
        loop {
            if let Some(i) = self.free.pop() {
                return i;
            }
            self.reap();
        }
    }
    fn reap(&mut self) {
        unsafe {
            let mut r: *mut spi_transaction_t = std::ptr::null_mut();
            if spi_device_get_trans_result(self.dev, &mut r, u32::MAX) == 0 {
                let u = (*r).user as usize;
                if u > 0 {
                    self.free.push(u - 1);
                }
            }
        }
    }
    fn submit(&mut self, i: usize, b: usize, rot: u8) {
        let (x0, x1) = band_span(b);
        let (y0, y1) = (b * BAND, b * BAND + BAND);
        let pixels = (x1 - x0) * BAND;
        // Where this band lies on the glass
        let (x0, x1, y0, y1) = match rot {
            0 => (x0, x1, y0, y1),
            1 => (W - y1, W - y0, x0, x1),
            2 => (W - x1, W - x0, W - y1, W - y0),
            _ => (y0, y1, W - x1, W - x0),
        };
        let (x1, y1) = (x1 - 1, y1 - 1);
        let s = &mut self.slots[i];
        unsafe {
            s.t = std::mem::zeroed();
            for (t, (c, a, e)) in s.t.iter_mut().zip([(0x2au64, x0, x1), (0x2b, y0, y1)]) {
                t.flags = SPI_TRANS_USE_TXDATA;
                t.cmd = 0x02;
                t.addr = c << 8;
                t.length = 32;
                t.__bindgen_anon_1.tx_data = [(a >> 8) as u8, a as u8, (e >> 8) as u8, e as u8];
            }
            let t = &mut s.t[2];
            t.flags = SPI_TRANS_MODE_QIO;
            t.cmd = 0x32;
            t.addr = 0x2c << 8;
            t.length = pixels * 16;
            t.__bindgen_anon_1.tx_buffer = s.buf as *const c_void;
            t.user = (i + 1) as *mut c_void;
            for t in &mut s.t {
                let r = spi_device_queue_trans(self.dev, t, u32::MAX);
                debug_assert!(r == 0);
            }
        }
    }
}

struct Shared {
    q: Mutex<Queue>,
    frame: AtomicPtr<Frame>,
    next: AtomicUsize,
    rot: AtomicU8,
    go: Mutex<u32>,
    go_cv: Condvar,
    done: Mutex<u32>,
    done_cv: Condvar,
}

pub struct Display {
    sh: Arc<Shared>,
    scratch: Scratch,
    spare: Option<Box<[u16]>>,
    seq: u32,
}

fn scratch() -> Scratch {
    Scratch::with(internal(W * BAND, false), internal(LOW_LEN, false))
}

/// A quarter turn of a `w` x BAND block into `out`, which becomes BAND wide.
/// `cw` is clockwise.
#[inline(never)]
#[link_section = ".iram1.turn"]
fn quarter(src: &[u16], out: &mut [u16], w: usize, cw: bool) {
    let n = w * BAND;
    assert!(src.len() >= n && out.len() >= n);
    for row in 0..BAND {
        let s = &src[row * w..][..w];
        // SAFETY: indices are (0..w) * BAND + (0..BAND) < n.
        unsafe {
            if cw {
                let mut o = out.as_mut_ptr().add(BAND - 1 - row);
                for v in s {
                    *o = *v;
                    o = o.wrapping_add(BAND);
                }
            } else {
                let mut o = out.as_mut_ptr().add((w - 1) * BAND + row);
                for v in s {
                    *o = *v;
                    o = o.wrapping_sub(BAND);
                }
            }
        }
    }
}

fn work(sh: &Shared, s: &mut Scratch, spare: &mut Option<Box<[u16]>>) {
    let rot = sh.rot.load(Ordering::Acquire);
    let p = unsafe { &*sh.frame.load(Ordering::Acquire) };
    // Rows carried over between bands are only valid within one frame.
    s.low.next = usize::MAX;
    loop {
        // Small runs of neighbours let the shader reuse their shared rows.
        let first = sh.next.fetch_add(RUN, Ordering::AcqRel);
        if first >= BANDS {
            return;
        }
        for b in first..(first + RUN).min(BANDS) {
            let (i, buf) = {
                let mut q = sh.q.lock().unwrap();
                let i = q.take();
                (i, q.slots[i].buf)
            };
            let out = unsafe { std::slice::from_raw_parts_mut(buf, W * BAND) };
            match rot {
                0 => drop(render_band(p, b, s, out)),
                2 => {
                    let n = render_band(p, b, s, out);
                    reverse(&mut out[..n]);
                }
                _ => {
                    let t = spare.get_or_insert_with(|| internal::<u16>(W * BAND, false));
                    let n = render_band(p, b, s, t);
                    quarter(t, out, n / BAND, rot == 1);
                }
            }
            sh.q.lock().unwrap().submit(i, b, rot);
        }
    }
}

impl Display {
    pub fn new() -> Result<Display> {
        let dev = unsafe {
            let mut bus: spi_bus_config_t = std::mem::zeroed();
            bus.__bindgen_anon_1.data0_io_num = PIN_D[0];
            bus.__bindgen_anon_2.data1_io_num = PIN_D[1];
            bus.sclk_io_num = PIN_SCK;
            bus.__bindgen_anon_3.data2_io_num = PIN_D[2];
            bus.__bindgen_anon_4.data3_io_num = PIN_D[3];
            bus.data4_io_num = -1;
            bus.data5_io_num = -1;
            bus.data6_io_num = -1;
            bus.data7_io_num = -1;
            bus.max_transfer_sz = SLOT_BYTES as i32;
            bus.flags = SPICOMMON_BUSFLAG_MASTER | SPICOMMON_BUSFLAG_QUAD;
            esp!(spi_bus_initialize(spi_host_device_t_SPI2_HOST, &bus, spi_common_dma_t_SPI_DMA_CH_AUTO))?;
            let mut d: spi_device_interface_config_t = std::mem::zeroed();
            d.command_bits = 8;
            d.address_bits = 24;
            d.mode = 0;
            d.clock_speed_hz = CLOCK_HZ;
            d.spics_io_num = PIN_CS;
            d.flags = SPI_DEVICE_HALFDUPLEX;
            d.queue_size = (SLOTS * 3) as i32;
            let mut h: spi_device_handle_t = std::ptr::null_mut();
            esp!(spi_bus_add_device(spi_host_device_t_SPI2_HOST, &d, &mut h))?;

            gpio_set_direction(PIN_RST, gpio_mode_t_GPIO_MODE_OUTPUT);
            gpio_set_level(PIN_RST, 1);
            esp_rom_delay_us(10_000);
            gpio_set_level(PIN_RST, 0);
            esp_rom_delay_us(20_000);
            gpio_set_level(PIN_RST, 1);
            std::thread::sleep(std::time::Duration::from_millis(120));
            h
        };
        let slots: Vec<Slot> = (0..SLOTS)
            .map(|_| Slot { buf: Box::leak(internal::<u16>(SLOT_BYTES / 2, true)).as_mut_ptr(), t: unsafe { std::mem::zeroed() } })
            .collect();
        let q = Queue { dev, slots: slots.into_boxed_slice(), free: (0..SLOTS).collect() };
        q.cmd(0x36, &[0x00])?;
        q.cmd(0x3a, &[0x55])?;
        for (c, d, ms) in INIT {
            q.cmd(*c, d)?;
            if *ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(*ms as u64));
            }
        }
        backlight_init();

        let sh = Arc::new(Shared {
            q: Mutex::new(q),
            frame: AtomicPtr::new(std::ptr::null_mut()),
            next: AtomicUsize::new(BANDS),
            rot: AtomicU8::new(0),
            go: Mutex::new(0),
            go_cv: Condvar::new(),
            done: Mutex::new(0),
            done_cv: Condvar::new(),
        });
        let s2 = sh.clone();
        crate::spawn("raster", 6144, 12, 0, move || {
            let mut sc = scratch();
            let mut spare = None;
            let mut seen = 0;
            loop {
                {
                    let mut g = s2.go.lock().unwrap();
                    while *g == seen {
                        g = s2.go_cv.wait(g).unwrap();
                    }
                    seen = *g;
                }
                work(&s2, &mut sc, &mut spare);
                *s2.done.lock().unwrap() = seen;
                s2.done_cv.notify_one();
            }
        })?;
        Ok(Display { sh, scratch: scratch(), spare: None, seq: 0 })
    }

    /// Quarter turns clockwise. Only between `finish` and `start`.
    pub fn rotate(&mut self, r: u8) {
        self.sh.rot.store(r & 3, Ordering::Release);
    }
    /// Hand a frame to the worker core. `f` must not change until `finish`.
    pub fn start(&mut self, f: &mut Frame) {
        self.seq = self.seq.wrapping_add(1);
        self.sh.frame.store(f, Ordering::Release);
        self.sh.next.store(0, Ordering::Release);
        *self.sh.go.lock().unwrap() = self.seq;
        self.sh.go_cv.notify_one();
    }
    /// Help rasterise what is left, then wait for the worker.
    pub fn finish(&mut self) {
        work(&self.sh, &mut self.scratch, &mut self.spare);
        let mut d = self.sh.done.lock().unwrap();
        while *d != self.seq {
            d = self.sh.done_cv.wait(d).unwrap();
        }
    }

    /// Re-render the current frame and stream it as raw RGB565 (devtools).
    #[cfg(feature = "devtools")]
    pub fn dump(&mut self, p: &Frame, mut sink: impl FnMut(&[u8])) {
        let mut out = internal::<u16>(W * BAND, false);
        let mut line = vec![0u16; W];
        self.scratch.low.next = usize::MAX;
        for b in 0..BANDS {
            render_band(p, b, &mut self.scratch, &mut out);
            let (x0, x1) = band_span(b);
            for r in 0..BAND {
                line.fill(0);
                line[x0..x1].copy_from_slice(&out[r * (x1 - x0)..(r + 1) * (x1 - x0)]);
                let bytes = unsafe { std::slice::from_raw_parts(line.as_ptr() as *const u8, W * 2) };
                sink(bytes);
            }
        }
    }
}

fn backlight_init() {
    unsafe {
        let mut t: ledc_timer_config_t = std::mem::zeroed();
        t.speed_mode = ledc_mode_t_LEDC_LOW_SPEED_MODE;
        t.duty_resolution = 12;
        t.timer_num = ledc_timer_t_LEDC_TIMER_0;
        t.freq_hz = 10_000;
        t.clk_cfg = soc_periph_ledc_clk_src_legacy_t_LEDC_AUTO_CLK;
        ledc_timer_config(&t);
        let mut c: ledc_channel_config_t = std::mem::zeroed();
        c.gpio_num = PIN_BL;
        c.speed_mode = ledc_mode_t_LEDC_LOW_SPEED_MODE;
        c.channel = ledc_channel_t_LEDC_CHANNEL_0;
        c.timer_sel = ledc_timer_t_LEDC_TIMER_0;
        ledc_channel_config(&c);
    }
}
pub fn backlight(v: f32) {
    // Perceptual curve
    let d = (v.clamp(0.0, 1.0).powf(1.8) * 4095.0) as u32;
    let d = if v > 0.0 { d.max(12) } else { 0 };
    unsafe {
        ledc_set_duty(ledc_mode_t_LEDC_LOW_SPEED_MODE, ledc_channel_t_LEDC_CHANNEL_0, d);
        ledc_update_duty(ledc_mode_t_LEDC_LOW_SPEED_MODE, ledc_channel_t_LEDC_CHANNEL_0);
    }
}
