use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub serial: String,
    pub state: String,
    pub model: String,
    pub android: String,
    pub ip: String,
    pub battery: String,
}

pub fn command() -> Command {
    let mut command = Command::new(crate::tool("adb"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

pub fn watch(tx: Sender<Result<Vec<Device>, String>>, ctx: eframe::egui::Context) {
    thread::spawn(move || {
        let mut last_error = None;
        loop {
            let result = connect().and_then(|mut stream| {
                let mut cache: HashMap<String, Device> = HashMap::new();
                let mut frame = String::new();
                loop {
                    // Peek before reading a whole frame: a timeout must not discard a partial header.
                    stream.set_read_timeout(if cache.is_empty() {
                        None
                    } else {
                        Some(Duration::from_secs(120))
                    })?;
                    match stream.peek(&mut [0]) {
                        Ok(_) => {
                            stream.set_read_timeout(None)?;
                            frame = read_frame(&mut stream)?;
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                            ) =>
                        {
                            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                                continue;
                            }
                            for device in cache.values_mut() {
                                let out = command()
                                    .args(["-s", &device.serial, "shell", "dumpsys battery"])
                                    .output();
                                if let Ok(out) = out {
                                    if let Some(level) = String::from_utf8_lossy(&out.stdout)
                                        .lines()
                                        .find_map(|s| s.trim().strip_prefix("level:"))
                                    {
                                        device.battery = format!("{}%", level.trim());
                                    }
                                }
                            }
                        }
                        Err(e) => return Err(e),
                    }
                    let devices = update_devices(&frame, &mut cache);
                    if tx.send(Ok(devices)).is_err() {
                        return Ok(());
                    }
                    last_error = None;
                    ctx.request_repaint();
                }
            });
            match result {
                Ok(()) => return,
                Err(error) => {
                    let message = format!("ADB: {error}");
                    if last_error.as_ref() != Some(&message) {
                        if tx.send(Err(message.clone())).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                        last_error = Some(message);
                    }
                }
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}

fn connect() -> io::Result<TcpStream> {
    let mut stream = match TcpStream::connect(("127.0.0.1", 5037)) {
        Ok(stream) => stream,
        Err(_) => {
            let output = command().arg("start-server").output()?;
            if !output.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                ));
            }
            TcpStream::connect(("127.0.0.1", 5037))?
        }
    };
    let service = "host:track-devices";
    write!(stream, "{:04x}{service}", service.len())?;
    let mut status = [0; 4];
    stream.read_exact(&mut status)?;
    match &status {
        b"OKAY" => Ok(stream),
        b"FAIL" => Err(io::Error::other(read_frame(&mut stream)?)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown ADB response",
        )),
    }
}

fn read_frame(reader: &mut impl Read) -> io::Result<String> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = std::str::from_utf8(&length)
        .ok()
        .and_then(|hex| usize::from_str_radix(hex, 16).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid ADB frame length"))?;
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn update_devices(frame: &str, cache: &mut HashMap<String, Device>) -> Vec<Device> {
    let mut devices = Vec::new();
    for (serial, state) in frame.lines().filter_map(|line| line.split_once('\t')) {
        let mut device = Device {
            serial: serial.to_owned(),
            state: state.to_owned(),
            model: String::new(),
            android: String::new(),
            ip: String::new(),
            battery: String::new(),
        };
        if state == "device" {
            device = cache.remove(serial).unwrap_or_else(|| details(device));
        }
        devices.push(device);
    }
    cache.clear();
    cache.extend(
        devices
            .iter()
            .filter(|d| d.state == "device")
            .map(|d| (d.serial.clone(), d.clone())),
    );
    devices
}

fn details(mut device: Device) -> Device {
    let output = command()
        .args(["-s", &device.serial, "shell", "getprop ro.product.model; getprop ro.build.version.release; ip -o -4 addr show wlan0; dumpsys battery"])
        .output();
    if let Ok(output) = output {
        fill_details(&mut device, &String::from_utf8_lossy(&output.stdout));
    }
    device
}

fn fill_details(device: &mut Device, output: &str) {
    let mut lines = output.lines();
    device.model = lines.next().unwrap_or_default().trim().to_owned();
    device.android = lines.next().unwrap_or_default().trim().to_owned();
    for line in lines {
        if let Some(address) = line
            .split_whitespace()
            .skip_while(|word| *word != "inet")
            .nth(1)
        {
            device.ip = address.split('/').next().unwrap_or_default().to_owned();
        }
        if let Some(level) = line.trim().strip_prefix("level:") {
            device.battery = format!("{}%", level.trim());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_include_empty_device_lists() {
        let mut stream = &b"000btest\tdevice0000"[..];
        assert_eq!(read_frame(&mut stream).unwrap(), "test\tdevice");
        assert_eq!(read_frame(&mut stream).unwrap(), "");
        assert!(read_frame(&mut stream).is_err());
        assert!(read_frame(&mut &b"nope"[..]).is_err());
    }

    #[test]
    fn caches_details_only_while_connected() {
        let mut device = Device {
            serial: "123".into(),
            state: "device".into(),
            model: String::new(),
            android: String::new(),
            ip: String::new(),
            battery: String::new(),
        };
        fill_details(
            &mut device,
            "Pixel 7\r\n14\r\n13: wlan0 inet 192.168.1.7/24 scope global\r\n  level: 87\r\n",
        );
        assert_eq!(device.model, "Pixel 7");
        assert_eq!(device.android, "14");
        assert_eq!(device.ip, "192.168.1.7");
        assert_eq!(device.battery, "87%");
        let mut cache = HashMap::from([(device.serial.clone(), device.clone())]);
        let devices = update_devices("123\tdevice\n456\tunauthorized\n", &mut cache);
        assert_eq!(devices[0], device);
        assert_eq!(devices[1].state, "unauthorized");
        assert_eq!(cache.len(), 1);
        assert!(update_devices("", &mut cache).is_empty());
        assert!(cache.is_empty());
    }
}
