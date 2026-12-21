use std::io::{self, Read, Write};
use std::net::TcpStream;

pub fn request(stream: &mut TcpStream, service: &str) -> io::Result<()> {
    write!(stream, "{:04x}{service}", service.len())?;
    let mut status = [0; 4];
    stream.read_exact(&mut status)?;
    match &status {
        b"OKAY" => Ok(()),
        b"FAIL" => Err(io::Error::other(read_frame(stream)?)),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown ADB response",
        )),
    }
}

pub fn read_frame(reader: &mut impl Read) -> io::Result<String> {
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
