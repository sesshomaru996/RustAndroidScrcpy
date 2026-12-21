use std::path::PathBuf;

pub fn tool(name: &str) -> PathBuf {
    let file = if name == "scrcpy-server" {
        name.to_owned()
    } else {
        format!("{name}.exe")
    };
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_owned();
    let mut folders = vec![dir.join("tools")];
    if let Some(target) = dir.ancestors().find(|p| p.ends_with("target")) {
        folders.push(target.join("vendor/scrcpy-win64-v5.1"));
    }
    for folder in folders {
        let p = folder.join(&file);
        if p.is_file() {
            return p;
        }
    }
    file.into()
}

pub fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("RustAndroidScrcpy")
}

pub fn dir(serial: &str) -> PathBuf {
    // Escape separators and case differences so two ADB serials never share a Windows lease.
    use std::fmt::Write;
    let mut name = String::from("d-");
    for b in serial.bytes() {
        match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => name.push(b as char),
            b'.' if !serial.ends_with('.') => name.push('.'),
            _ => write!(&mut name, "%{b:02x}").unwrap(),
        }
    }
    root().join("automation").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serials_are_single_distinct_windows_folders() {
        assert_eq!(dir("../bad:1").parent().unwrap(), root().join("automation"));
        assert_ne!(dir("ip:5555"), dir("ip_5555"));
        assert_ne!(dir("ABC"), dir("abc"));
    }
}
