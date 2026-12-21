use crate::adb;
use eframe::egui::ColorImage;
use qrcode::QrCode;
use std::{
    io::Write,
    net::SocketAddr,
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub struct Qr {
    pub image: ColorImage,
    name: String,
    password: String,
}

impl Qr {
    pub fn new() -> Result<Self, String> {
        let mut bytes = [0; 24];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let hex = |part: &[u8]| part.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let name = format!("studio-{}", hex(&bytes[..8]));
        let password = hex(&bytes[8..]);
        let qr = QrCode::new(format!("WIFI:T:ADB;S:{name};P:{password};;"))
            .map_err(|e| e.to_string())?;
        let pixels = qr
            .render::<image::Luma<u8>>()
            .max_dimensions(250, 250)
            .build();
        let size = pixels.width() as usize;
        Ok(Self {
            image: ColorImage::from_gray([size, size], &pixels),
            name,
            password,
        })
    }

    pub fn wait(&self, cancel: &AtomicBool) -> Result<String, String> {
        let start = Instant::now();
        while !cancel.load(Ordering::Relaxed) {
            if start.elapsed() >= Duration::from_secs(120) {
                return Err(
                    "QR expired. Generate another QR or pair by code if mDNS is blocked.".into(),
                );
            }
            let listing = adb_output(&["mdns", "services"])?;
            if let Some((_, addr)) =
                services(&listing, "_adb-tls-pairing._tcp").find(|(name, _)| *name == self.name)
            {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                return pair_and_connect(addr, &self.password);
            }
            thread::sleep(Duration::from_millis(750));
        }
        Err("QR cancelled.".into())
    }
}

fn services<'a>(
    listing: &'a str,
    kind: &'static str,
) -> impl Iterator<Item = (&'a str, SocketAddr)> {
    listing.lines().filter_map(move |line| {
        let mut parts = line.split_whitespace();
        let name = parts.next()?;
        if parts.next()?.trim_end_matches('.') != kind {
            return None;
        }
        let addr = parts.next()?.parse::<SocketAddr>().ok()?;
        (addr.port() != 0).then_some((name, addr))
    })
}

fn adb_output(args: &[&str]) -> Result<String, String> {
    let out = adb::command()
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "ADB: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn pair(address: &str, code: &str) -> Result<String, String> {
    let addr = address
        .trim()
        .parse::<SocketAddr>()
        .ok()
        .filter(|a| a.port() != 0)
        .ok_or("Enter the pairing IP:port shown on the phone.")?;
    let code = code.trim();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter the six-digit pairing code.".into());
    }
    pair_and_connect(addr, code)
}

fn pair_and_connect(addr: SocketAddr, password: &str) -> Result<String, String> {
    // Keep the code out of process command lines.
    let mut child = adb::command()
        .arg("pair")
        .arg(addr.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let sent = writeln!(child.stdin.take().unwrap(), "{password}");
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if sent.is_err() || !out.status.success() || !stdout.contains("Successfully paired") {
        let detail = format!("{stdout} {}", String::from_utf8_lossy(&out.stderr))
            .replace("Enter pairing code:", "")
            .replace(password, "[hidden]");
        return Err(format!(
            "Pairing failed. Check the pairing port and retry. {}",
            detail.trim()
        ));
    }
    // ADB often auto-connects via the service name; avoid adding a duplicate IP transport.
    for _ in 0..6 {
        thread::sleep(Duration::from_millis(500));
        let Ok(listing) = adb_output(&["mdns", "services"]) else {
            break;
        };
        if let Some((name, endpoint)) = services(&listing, "_adb-tls-connect._tcp")
            .find(|(_, endpoint)| endpoint.ip() == addr.ip())
        {
            let connected = format!("{name}._adb-tls-connect._tcp\tdevice");
            let devices = adb_output(&["devices"]).unwrap_or_default();
            if devices.lines().any(|line| line == connected) {
                return Ok(format!("Paired and connected to {endpoint}."));
            }
            let result = adb_output(&["connect", &endpoint.to_string()]).unwrap_or_else(|e| e);
            return Ok(format!("Paired. {result}"));
        };
    }
    Ok(
        "Paired. If not listed, connect using the IP:port on the main Wireless debugging screen."
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_pairing_and_connection_ports() {
        let listing = "List of discovered mdns services\nstudio-abc _adb-tls-pairing._tcp. 192.168.1.1:33333\nadb-x\t_adb-tls-connect._tcp\t192.168.1.1:42222\nbad _adb-tls-connect._tcp invalid";
        assert_eq!(
            services(listing, "_adb-tls-pairing._tcp").next().unwrap().0,
            "studio-abc"
        );
        assert_eq!(
            services(listing, "_adb-tls-connect._tcp").collect::<Vec<_>>(),
            vec![("adb-x", "192.168.1.1:42222".parse().unwrap())]
        );
    }

    #[test]
    fn rejects_invalid_inputs_and_cancelled_qr_before_adb() {
        assert!(pair("192.168.1.1:0", "123456").is_err());
        assert!(pair("192.168.1.1:1234", "12345a").is_err());
        let qr = Qr::new().unwrap();
        assert_ne!(qr.password, Qr::new().unwrap().password);
        assert!(qr.wait(&AtomicBool::new(true)).is_err());
    }
}
