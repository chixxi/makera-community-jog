//! Camera stream: network thread, JPEG decoder thread, shared picture.

use crate::spawn;
use anyhow::Result;
use esp_idf_svc::sys::*;
use knob_ui::camera::*;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Cam {
    pub ctl: Arc<Control>,
    pub view: Arc<Mutex<CamView>>,
    pub mail: Arc<Mailbox>,
    pub video: Arc<Video>,
    started: bool,
}

fn psram(n: usize) -> Box<[u16]> {
    unsafe {
        let p = heap_caps_aligned_calloc(16, n, 2, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT) as *mut u16;
        assert!(!p.is_null(), "out of PSRAM");
        Vec::from_raw_parts(p, n, n).into_boxed_slice()
    }
}

impl Cam {
    pub fn new() -> Cam {
        Cam {
            ctl: Default::default(),
            view: Default::default(),
            mail: Default::default(),
            video: Arc::new(Video::new(480, 360, psram)),
            started: false,
        }
    }
    /// Threads are only created once the camera is first looked at.
    pub fn watch(&mut self, on: bool, host: String) -> Result<()> {
        *self.ctl.host.lock().unwrap() = host;
        if on {
            self.video.clear();
            self.start()?;
        }
        self.ctl.on.store(on, Ordering::Relaxed);
        Ok(())
    }
    pub fn start(&mut self) -> Result<()> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        let (c, v, m) = (self.ctl.clone(), self.view.clone(), self.mail.clone());
        spawn("camera", 6144, 5, 0, move || run(c, v, m))?;
        let (m, v) = (self.mail.clone(), self.video.clone());
        // Below the rasteriser: pictures use whatever time the UI leaves over.
        let mut work = Work::new();
        let mut stat = (0i64, 0i64, 0i64);
        spawn("jpeg", 8192, 4, -1, move || loop {
            if let Some(j) = m.take(Duration::from_secs(2)) {
                let t = unsafe { esp_timer_get_time() };
                let r = decode(&v, &j, &mut work);
                stat.0 += 1;
                stat.1 += unsafe { esp_timer_get_time() } - t;
                if stat.0 >= 20 {
                    log::info!("jpeg {:?}, {} ms each, {:.1}/s", r, stat.1 / 20_000, 20e6 / (unsafe { esp_timer_get_time() } - stat.2) as f32);
                    stat = (0, 0, unsafe { esp_timer_get_time() });
                }
            }
        })
    }
}

/// The Z1 streams 640x480 unless somebody changed it in its web page. That size
/// takes the fast path: decode a few lines at a time, shrink them 4:3 ourselves.
/// Anything else goes through the decoder's own, slower, scaler.
pub fn decode(v: &Video, jpg: &[u8], work: &mut Work) -> Result<(), i32> {
    const OK: i32 = jpeg_error_t_JPEG_ERR_OK;
    unsafe {
        let open = |block: bool| -> Result<(jpeg_dec_handle_t, jpeg_dec_io_t, jpeg_dec_header_info_t), i32> {
            let mut cfg: jpeg_dec_config_t = std::mem::zeroed();
            cfg.output_type = jpeg_pixel_format_t_JPEG_PIXEL_FORMAT_RGB565_LE;
            cfg.block_enable = block;
            if !block {
                cfg.scale = jpeg_resolution_t { width: v.w as u16, height: v.h as u16 };
            }
            let mut h: jpeg_dec_handle_t = std::ptr::null_mut();
            let e = jpeg_dec_open(&mut cfg, &mut h);
            if e != OK {
                return Err(e);
            }
            let mut io: jpeg_dec_io_t = std::mem::zeroed();
            io.inbuf = jpg.as_ptr() as *mut u8;
            io.inbuf_len = jpg.len() as i32;
            let mut info: jpeg_dec_header_info_t = std::mem::zeroed();
            let e = jpeg_dec_parse_header(h, &mut io, &mut info);
            if e != OK {
                jpeg_dec_close(h);
                return Err(e);
            }
            Ok((h, io, info))
        };
        // Some encoders end in a way the decoder dislikes; the picture is still
        // whole if the file is.
        let fine = |e: i32, last: bool| e == OK || (last && e == jpeg_error_t_JPEG_ERR_BAD_DATA && jpg.ends_with(&[0xff, 0xd9]));
        let (h, mut io, info) = open(true)?;
        if (info.width as usize, info.height as usize) != (640, 480) {
            jpeg_dec_close(h);
            let (h, mut io, _) = open(false)?;
            let mut e = OK;
            v.write(|b| {
                io.outbuf = b.as_mut_ptr() as *mut u8;
                e = jpeg_dec_process(h, &mut io);
                fine(e, true)
            });
            jpeg_dec_close(h);
            return if fine(e, true) { Ok(()) } else { Err(e) };
        }
        let mut e = OK;
        let mut blocks = 0;
        jpeg_dec_get_process_count(h, &mut blocks);
        v.write(|b| {
            let mut y = 0; // output row
            for n in 0..blocks {
                io.outbuf = work.block.as_mut_ptr() as *mut u8;
                e = jpeg_dec_process(h, &mut io);
                if !fine(e, n + 1 == blocks) {
                    return false;
                }
                let rows = io.out_size as usize / (640 * 2);
                for g in work.block[..rows * 640].chunks_exact(640 * 4) {
                    shrink(g, &mut work.tmp, &mut b[y * 480..(y + 3) * 480]);
                    y += 3;
                    if y + 3 > 360 {
                        break;
                    }
                }
            }
            true
        });
        jpeg_dec_close(h);
        if fine(e, true) {
            Ok(())
        } else {
            Err(e)
        }
    }
}

/// Scratch for one decoder thread.
pub struct Work {
    block: Box<[u16]>,
    tmp: Box<[u32; 320]>,
}
impl Work {
    pub fn new() -> Work {
        Work { block: psram(640 * 16), tmp: Box::new([0; 320]) }
    }
}

/// 4x4 source pixels to 3x3, box weighted, two pixels per word vertically.
fn shrink(src: &[u16], tmp: &mut [u32; 320], dst: &mut [u16]) {
    #[inline(always)]
    fn av2(a: u32, b: u32) -> u32 {
        (a & b) + (((a ^ b) & 0xf7de_f7de) >> 1)
    }
    // SAFETY: 4-aligned (16-byte aligned block, rows of 1280 bytes).
    let w = unsafe { std::slice::from_raw_parts(src.as_ptr() as *const u32, 1280) };
    let (r0, rest) = w.split_at(320);
    let (r1, rest) = rest.split_at(320);
    let (r2, r3) = rest.split_at(320);
    for k in 0..3 {
        match k {
            0 => (0..320).for_each(|i| tmp[i] = av2(r0[i], av2(r0[i], r1[i]))),
            1 => (0..320).for_each(|i| tmp[i] = av2(r1[i], r2[i])),
            _ => (0..320).for_each(|i| tmp[i] = av2(r3[i], av2(r2[i], r3[i]))),
        }
        for (o, t) in dst[k * 480..(k + 1) * 480].chunks_exact_mut(3).zip(tmp.chunks_exact(2)) {
            // t[0] = b:a, t[1] = d:c
            let (a, b, c, d) = (t[0] & 0xffff, t[0] >> 16, t[1] & 0xffff, t[1] >> 16);
            o[0] = av2(a, av2(a, b)) as u16;
            o[1] = av2(b, c) as u16;
            o[2] = av2(d, av2(c, d)) as u16;
        }
    }
}
