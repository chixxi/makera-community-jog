//! Address resolution without broadcasts.
//!
//! Some access points stop delivering broadcast frames to a 2.4 GHz station
//! while unicast keeps flowing. The knob then never hears the machine ask
//! "who has 10.1.1.197?", the machine never learns where to answer, and every
//! connection times out although both are on the network. Sending our ARP
//! request straight to the machine's remembered hardware address tells it
//! where we are, and its unicast reply tells lwIP where it is.

use esp_idf_svc::sys::*;
use knob_ui::machine::Arp;
use std::net::Ipv4Addr;

extern "C" {
    // Not in the generated bindings. Hands an Ethernet frame to the Wi-Fi driver,
    // the same way lwIP's own output does.
    fn esp_wifi_internal_tx(ifx: wifi_interface_t, buf: *mut core::ffi::c_void, len: u16) -> i32;
    fn etharp_get_entry(i: usize, ip: *mut *mut u32, netif: *mut *mut core::ffi::c_void, eth: *mut *mut [u8; 6]) -> i32;
}

pub const ARP: Arp = Arp { nudge, lookup };

fn own() -> Option<([u8; 6], [u8; 4])> {
    let mut mac = [0u8; 6];
    let mut info: esp_netif_ip_info_t = unsafe { core::mem::zeroed() };
    unsafe {
        if esp_wifi_get_mac(wifi_interface_t_WIFI_IF_STA, mac.as_mut_ptr()) != ESP_OK {
            return None;
        }
        let n = esp_netif_get_handle_from_ifkey(c"WIFI_STA_DEF".as_ptr());
        if n.is_null() || esp_netif_get_ip_info(n, &mut info) != ESP_OK {
            return None;
        }
    }
    let ip = info.ip.addr.to_le_bytes();
    (ip != [0; 4]).then_some((mac, ip))
}

fn nudge(ip: Ipv4Addr, to: [u8; 6]) {
    let Some((me, my_ip)) = own() else { return };
    let mut f = [0u8; 42];
    f[0..6].copy_from_slice(&to);
    f[6..12].copy_from_slice(&me);
    // ARP, Ethernet/IPv4, request
    f[12..22].copy_from_slice(&[0x08, 0x06, 0x00, 0x01, 0x08, 0x00, 6, 4, 0x00, 0x01]);
    f[22..28].copy_from_slice(&me);
    f[28..32].copy_from_slice(&my_ip);
    f[38..42].copy_from_slice(&ip.octets());
    let r = unsafe { esp_wifi_internal_tx(wifi_interface_t_WIFI_IF_STA, f.as_mut_ptr().cast(), f.len() as u16) };
    if r != 0 {
        log::warn!("arp: direct request to {ip} failed: {r}");
    }
}

fn lookup(ip: Ipv4Addr) -> Option<[u8; 6]> {
    let want = u32::from_le_bytes(ip.octets());
    // lwIP's table is small; entries past its end report 0.
    (0..32).find_map(|i| {
        let (mut a, mut n, mut e) = (core::ptr::null_mut(), core::ptr::null_mut(), core::ptr::null_mut());
        if unsafe { etharp_get_entry(i, &mut a, &mut n, &mut e) } == 0 || a.is_null() || e.is_null() {
            return None;
        }
        (unsafe { *a } == want).then(|| unsafe { *e })
    })
}
