//! Battery sense: GPIO1 (ADC1 channel 0) sees the 5 V rail through 10k/10k.

use esp_idf_svc::sys::*;
use std::sync::atomic::{AtomicU32, Ordering};

/// Rail in millivolts; 0 until the first reading or if the ADC failed.
static RAIL_MV: AtomicU32 = AtomicU32::new(0);

pub fn rail() -> Option<f32> {
    match RAIL_MV.load(Ordering::Relaxed) {
        0 => None,
        mv => Some(mv as f32 / 1000.0),
    }
}

/// Reads twice a second on a small thread of its own.
pub fn start() -> anyhow::Result<()> {
    crate::spawn("power", 3072, 2, 0, move || unsafe {
        let mut unit: adc_oneshot_unit_handle_t = std::ptr::null_mut();
        let init = adc_oneshot_unit_init_cfg_t { unit_id: adc_unit_t_ADC_UNIT_1, ..Default::default() };
        if adc_oneshot_new_unit(&init, &mut unit) != 0 {
            log::warn!("battery: no ADC");
            return;
        }
        let ch = adc_channel_t_ADC_CHANNEL_0;
        let cfg = adc_oneshot_chan_cfg_t { atten: adc_atten_t_ADC_ATTEN_DB_12, bitwidth: adc_bitwidth_t_ADC_BITWIDTH_DEFAULT };
        if adc_oneshot_config_channel(unit, ch, &cfg) != 0 {
            log::warn!("battery: channel");
            return;
        }
        let mut cali: adc_cali_handle_t = std::ptr::null_mut();
        let cc = adc_cali_curve_fitting_config_t { unit_id: adc_unit_t_ADC_UNIT_1, chan: ch, atten: adc_atten_t_ADC_ATTEN_DB_12, bitwidth: adc_bitwidth_t_ADC_BITWIDTH_DEFAULT };
        let calibrated = adc_cali_create_scheme_curve_fitting(&cc, &mut cali) == 0;
        let mut logged = 0u32;
        loop {
            let (mut sum, mut n) = (0i32, 0);
            for _ in 0..16 {
                let mut raw = 0i32;
                if adc_oneshot_read(unit, ch, &mut raw) == 0 {
                    let mut mv = 0i32;
                    if calibrated && adc_cali_raw_to_voltage(cali, raw, &mut mv) == 0 {
                        sum += mv;
                    } else {
                        // Uncalibrated: 12 dB is about 3.1 V full scale.
                        sum += raw * 3100 / 4095;
                    }
                    n += 1;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if n > 0 {
                let rail = (sum / n * 2).max(1) as u32;
                RAIL_MV.store(rail, Ordering::Relaxed);
                if logged % 120 == 0 {
                    log::info!("battery: rail {} mV", rail);
                }
                logged += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    })
}
