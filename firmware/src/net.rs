//! Wi-Fi station management: scanning, joining, roaming between known networks.

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sntp::EspSntp;
use esp_idf_svc::sys::*;
use esp_idf_svc::wifi::{AuthMethod, ClientConfiguration, Configuration, EspWifi, WifiEvent};
use knob_ui::env::{Join, ScanNet, WifiState, WifiView};
use knob_ui::settings::Net;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Cmd {
    Scan,
    Join { ssid: String, pass: String },
    Forget(String),
    Known(Vec<Net>),
}

static REASON: AtomicI32 = AtomicI32::new(0);

pub fn start(modem: Modem<'static>, loop_: EspSystemEventLoop, nvs: EspDefaultNvsPartition, view: Arc<Mutex<WifiView>>, rx: Receiver<Cmd>) -> Result<()> {
    crate::spawn("wifi-mgr", 8192, 4, 0, move || {
        if let Err(e) = run(modem, loop_, nvs, view, rx) {
            log::error!("wifi manager: {e:?}");
        }
    })
}

struct Mgr {
    w: EspWifi<'static>,
    view: Arc<Mutex<WifiView>>,
    known: Vec<Net>,
}

fn run(modem: Modem<'static>, loop_: EspSystemEventLoop, nvs: EspDefaultNvsPartition, view: Arc<Mutex<WifiView>>, rx: Receiver<Cmd>) -> Result<()> {
    let _sub = loop_.subscribe::<WifiEvent, _>(|e| {
        if let WifiEvent::StaDisconnected(d) = e {
            REASON.store(d.reason() as i32, Ordering::Relaxed);
        }
    })?;
    let mut w = EspWifi::new(modem, loop_.clone(), Some(nvs))?;
    w.set_configuration(&Configuration::Client(ClientConfiguration { auth_method: AuthMethod::None, ..Default::default() }))?;
    w.start()?;
    unsafe {
        // Jog latency matters more than power here.
        esp_wifi_set_ps(wifi_ps_type_t_WIFI_PS_NONE);
        esp_wifi_set_storage(wifi_storage_t_WIFI_STORAGE_RAM);
    }
    let mut m = Mgr { w, view, known: vec![] };
    let mut sntp: Option<EspSntp> = None;
    let mut next_try = Instant::now();
    let mut next_rssi = Instant::now();
    let mut fails = 0u32;
    let mut was_up = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Cmd::Scan) => {
                m.scan();
            }
            Ok(Cmd::Join { ssid, pass }) => {
                m.view.lock().unwrap().join = Join::Working;
                let r = m.connect(&ssid, &pass, Duration::from_secs(16));
                let mut v = m.view.lock().unwrap();
                match r {
                    Ok(()) => {
                        // Filled before `join`, so the UI never sees Ok without an address.
                        v.ssid = ssid;
                        v.ip = m.w.sta_netif().get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default();
                        v.state = WifiState::Up;
                        v.join = Join::Ok;
                    }
                    Err(e) => v.join = Join::Failed(e),
                }
                fails = 0;
                next_try = Instant::now() + Duration::from_secs(2);
            }
            Ok(Cmd::Forget(s)) => {
                m.known.retain(|n| n.ssid != s);
                let cur = m.view.lock().unwrap().ssid == s;
                if cur {
                    let _ = m.w.disconnect();
                    let mut v = m.view.lock().unwrap();
                    v.ssid.clear();
                    v.ip.clear();
                }
            }
            Ok(Cmd::Known(k)) => m.known = k,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        let up = m.w.is_up().unwrap_or(false);
        if up {
            if sntp.is_none() {
                sntp = EspSntp::new_default().ok();
            }
            if !was_up || Instant::now() >= next_rssi {
                next_rssi = Instant::now() + Duration::from_secs(2);
                let mut ap: wifi_ap_record_t = unsafe { std::mem::zeroed() };
                let ok = unsafe { esp_wifi_sta_get_ap_info(&mut ap) } == 0;
                let ip = m.w.sta_netif().get_ip_info().map(|i| i.ip.to_string()).unwrap_or_default();
                let mut v = m.view.lock().unwrap();
                v.state = WifiState::Up;
                v.ip = ip;
                if ok {
                    v.rssi = ap.rssi;
                    let n = ap.ssid.iter().position(|c| *c == 0).unwrap_or(ap.ssid.len());
                    v.ssid = String::from_utf8_lossy(&ap.ssid[..n]).into();
                }
            }
            fails = 0;
        } else {
            let mut v = m.view.lock().unwrap();
            if m.known.is_empty() {
                v.state = WifiState::Idle;
                v.ssid.clear();
            } else if v.state != WifiState::Connecting {
                v.state = WifiState::Retry;
            }
            drop(v);
            if !m.known.is_empty() && Instant::now() >= next_try {
                m.roam();
                fails += 1;
                next_try = Instant::now() + Duration::from_secs((2 * fails as u64).min(15));
            }
        }
        was_up = up;
    }
}

impl Mgr {
    fn scan(&mut self) -> Vec<ScanNet> {
        self.view.lock().unwrap().scanning = true;
        let mut nets: Vec<ScanNet> = vec![];
        match self.w.scan() {
            Ok(list) => {
                for a in list {
                    if a.ssid.is_empty() {
                        continue;
                    }
                    let n = ScanNet {
                        ssid: a.ssid.as_str().into(),
                        rssi: a.signal_strength,
                        secure: !matches!(a.auth_method, Some(AuthMethod::None)),
                    };
                    match nets.iter_mut().find(|x| x.ssid == n.ssid) {
                        Some(x) if x.rssi < n.rssi => *x = n,
                        Some(_) => {}
                        None => nets.push(n),
                    }
                }
                nets.sort_by_key(|n| -(n.rssi as i32));
                nets.truncate(24);
            }
            Err(e) => log::warn!("scan: {e}"),
        }
        let mut v = self.view.lock().unwrap();
        v.scanning = false;
        if !nets.is_empty() {
            v.nets = nets.clone();
        }
        nets
    }

    /// Strongest visible known network first; then blind attempts in case one
    /// of them is hidden.
    fn roam(&mut self) {
        self.view.lock().unwrap().state = WifiState::Connecting;
        let seen = self.scan();
        let mut order: Vec<Net> = seen.iter().filter_map(|s| self.known.iter().find(|k| k.ssid == s.ssid).cloned()).collect();
        if order.is_empty() {
            order = self.known.iter().take(2).cloned().collect();
        }
        for n in order {
            if self.connect(&n.ssid, &n.pass, Duration::from_secs(10)).is_ok() {
                return;
            }
        }
        self.view.lock().unwrap().state = WifiState::Retry;
    }

    fn connect(&mut self, ssid: &str, pass: &str, limit: Duration) -> Result<(), String> {
        {
            let mut v = self.view.lock().unwrap();
            v.state = WifiState::Connecting;
            v.ssid = ssid.into();
            v.ip.clear();
        }
        let _ = self.w.disconnect();
        std::thread::sleep(Duration::from_millis(150));
        REASON.store(0, Ordering::Relaxed);
        let cfg = ClientConfiguration {
            ssid: ssid.try_into().map_err(|_| "Name too long".to_string())?,
            password: pass.try_into().map_err(|_| "Password too long".to_string())?,
            // Minimum accepted security; stronger modes are negotiated.
            auth_method: if pass.is_empty() { AuthMethod::None } else { AuthMethod::WPA },
            ..Default::default()
        };
        self.w.set_configuration(&Configuration::Client(cfg)).map_err(|e| e.to_string())?;
        self.w.connect().map_err(|e| e.to_string())?;
        let t = Instant::now();
        let mut retries = 0;
        while t.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(60));
            if self.w.is_up().unwrap_or(false) {
                return Ok(());
            }
            let r = REASON.swap(0, Ordering::Relaxed);
            if r != 0 {
                log::info!("wifi disconnect reason {r}");
                retries += 1;
                if retries >= 3 {
                    let _ = self.w.disconnect();
                    return Err(match r {
                        2 | 15 | 202 | 204 => "Wrong password".into(),
                        201 | 210 | 211 | 212 => "Network not found".into(),
                        _ => format!("Refused (reason {r})"),
                    });
                }
                std::thread::sleep(Duration::from_millis(250));
                let _ = self.w.connect();
            }
        }
        let linked = self.w.is_connected().unwrap_or(false);
        let _ = self.w.disconnect();
        Err(if linked { "No address from router".into() } else { "Timed out".into() })
    }
}
