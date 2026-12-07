use crate::machine::View;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ScanNet {
    pub ssid: String,
    pub rssi: i8,
    pub secure: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WifiState {
    /// Nothing configured
    #[default]
    Idle,
    Connecting,
    Up,
    /// Known networks not reachable, retrying
    Retry,
}
#[derive(Clone, Debug, Default)]
pub struct WifiView {
    pub state: WifiState,
    pub ssid: String,
    pub ip: String,
    pub rssi: i8,
    pub scanning: bool,
    pub nets: Vec<ScanNet>,
    /// Result of the most recent explicit join
    pub join: Join,
}
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Join {
    #[default]
    None,
    Working,
    Ok,
    Failed(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct LocalTime {
    pub h: u8,
    pub m: u8,
    /// Seconds including fraction
    pub s: f32,
    pub wday: u8,
    pub day: u8,
    /// 0-based
    pub mon: u8,
}
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub wifi: WifiView,
    pub machine: View,
    pub time: Option<LocalTime>,
    pub fps: f32,
    pub heap: u32,
    pub mac: String,
    pub camera: crate::camera::CamView,
    pub haptics_present: bool,
    /// The 5 V rail as measured, in volts (the cell when on battery)
    pub rail: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Haptic {
    Tick,
    Click,
    Reject,
    Confirm,
    Notify,
    Alarm,
}
#[derive(Clone, Debug)]
pub enum Action {
    WifiScan,
    WifiJoin { ssid: String, pass: String },
    WifiForget(String),
    Machine(crate::machine::Cmd),
    Save,
    /// 0.0–1.0
    Backlight(f32),
    Haptic(Haptic),
    Timezone(&'static str),
    /// Quarter turns of the picture, clockwise
    Rotate(u8),
    /// Open or close the camera stream
    Camera(bool),
    Restart,
    FactoryReset,
}
