use crate::{adb_wire, bridge};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

const SERVICE: &str = "localabstract:ras_inspector_v1";
const MAX_XML: usize = 16 * 1024 * 1024;

// An MCP worker or a batch reuses the channel; separate CLI invocations share the Android process.
thread_local! {
    static CHANNEL: RefCell<Option<(String,TcpStream)>> = const { RefCell::new(None) };
}

fn connect(serial: &str) -> io::Result<TcpStream> {
    let mut stream =
        TcpStream::connect_timeout(&([127, 0, 0, 1], 5037).into(), Duration::from_secs(1))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    adb_wire::request(&mut stream, &format!("host:transport:{serial}"))?;
    adb_wire::request(&mut stream, SERVICE)?;
    Ok(stream)
}

fn start(serial: &str) -> Result<TcpStream, String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let mut path = exe.with_file_name("tools").join("ras-inspector.jar");
    if !path.is_file() {
        if let Some(target) = exe.ancestors().find(|p| p.ends_with("target")) {
            path = target.join("ras-inspector.jar");
        }
    }
    let jar = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // No installed APK or TCP listener. The detached shell removes its private JAR on exit.
    // Windows adb shell stdin treats 0x1a as EOF; transmit only ASCII over this channel.
    let encoded = STANDARD.encode(&jar);
    let length = jar.len();
    let launch = format!(
        r#"set -e
umask 077
jar=$(mktemp /data/local/tmp/ras-inspector.XXXXXX)
trap 'rm -f "$jar"' EXIT
printf %s '{encoded}' | base64 -d > "$jar"
test "$(wc -c < "$jar")" -eq {length}
chmod 400 "$jar"
CLASSPATH="$jar" nohup sh -c 'app_process /system/bin RasInspector; rm -f "$CLASSPATH"' </dev/null >/dev/null 2>&1 &
trap - EXIT"#
    );
    bridge::input(serial, &launch)?;
    let start = Instant::now();
    loop {
        thread::sleep(Duration::from_millis(60));
        match connect(serial) {
            Ok(stream) => return Ok(stream),
            Err(e) if start.elapsed() >= Duration::from_secs(2) => {
                return Err(format!("Inspector did not start: {e}"))
            }
            Err(_) => bridge::check(serial)?,
        }
    }
}

fn read_xml(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut size = [0; 4];
    reader.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if !(1..=MAX_XML).contains(&size) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid inspector frame size",
        ));
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn cached(serial: &str) -> Option<TcpStream> {
    CHANNEL
        .take()
        .filter(|(device, _)| device == serial)
        .map(|(_, stream)| stream)
}

fn dump(serial: &str, mut stream: TcpStream) -> io::Result<Vec<u8>> {
    stream.write_all(b"D")?;
    let xml = read_xml(&mut stream)?;
    CHANNEL.set(Some((serial.into(), stream)));
    Ok(xml)
}

pub fn snapshot(serial: &str) -> Result<Vec<u8>, String> {
    if let Some(stream) = cached(serial) {
        if let Ok(xml) = dump(serial, stream) {
            return Ok(xml);
        }
    }
    // A dead channel can be retried safely: no input events are ever sent through it.
    let stream = connect(serial).or_else(|_| start(serial))?;
    dump(serial, stream).map_err(|e| format!("Persistent UI read failed: {e}"))
}

pub fn stop(serial: &str) -> io::Result<()> {
    drop(cached(serial));
    if let Ok(mut stream) = connect(serial) {
        stream.write_all(b"Q")?;
        let mut end = [0];
        match stream.read(&mut end) {
            Ok(0) => (),
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => (),
            Err(e) => return Err(e),
            _ => return Err(io::Error::other("Unexpected inspector response")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_frames_do_not_consume_the_next_response() {
        let mut input = &b"\0\0\0\x03abc\0\0\0\x01x"[..];
        assert_eq!(read_xml(&mut input).unwrap(), b"abc");
        assert_eq!(read_xml(&mut input).unwrap(), b"x");
        for data in [b"\0\0\0\0".as_slice(), b"\xff\xff\xff\xff", b"\0\0\0\x03ab"] {
            assert!(read_xml(&mut &data[..]).is_err());
        }
    }
}
