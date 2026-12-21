use eframe::egui::{ColorImage, Context};
use std::io::{self, BufRead, BufReader, Read};
use std::net::{Shutdown, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

const WIDTH: usize = 216;
const HEIGHT: usize = 384;
const VERSION: &str = "5.1";
static NEXT_ID: AtomicU32 = AtomicU32::new(0);
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

struct WorkerGuard;

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        ACTIVE_WORKERS.fetch_sub(1, Ordering::Release);
    }
}

// The UI drops its previews first; give their workers time to release the tunnels.
pub fn shutdown() {
    let deadline = Instant::now() + Duration::from_secs(8);
    while ACTIVE_WORKERS.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
}

struct Shared {
    stop: AtomicBool,
    frame: Mutex<Option<ColorImage>>,
    status: Mutex<String>,
    ctx: Context,
}

impl Shared {
    fn set_status(&self, status: impl Into<String>) {
        *self.status.lock().unwrap() = status.into();
        self.ctx.request_repaint();
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

pub struct Preview {
    shared: Arc<Shared>,
}

impl Preview {
    pub fn start(serial: String, ctx: Context, gpu: bool) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            frame: Mutex::new(None),
            status: Mutex::new("Starting preview…".to_owned()),
            ctx,
        });
        let worker = shared.clone();
        ACTIVE_WORKERS.fetch_add(1, Ordering::Relaxed);
        thread::spawn(move || {
            let _guard = WorkerGuard;
            if gpu {
                if run(&serial, &worker, true).is_ok() || worker.stopped() {
                    return;
                }
                worker.set_status("GPU preview unavailable; switching to CPU…");
            }
            if let Err(error) = run(&serial, &worker, false) {
                if !worker.stopped() {
                    worker.set_status(format!("Preview: {error}"));
                }
            }
        });
        Self { shared }
    }

    pub fn frame(&self) -> Option<ColorImage> {
        self.shared.frame.lock().unwrap().take()
    }

    pub fn status(&self) -> String {
        self.shared.status.lock().unwrap().clone()
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn adb(serial: &str) -> Command {
    let mut command = crate::adb::command();
    command.args(["-s", serial]);
    command
}

fn checked_output(command: &mut Command) -> io::Result<String> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn capture_log(
    pipe: impl Read + Send + 'static,
    log: Arc<Mutex<String>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                *log.lock().unwrap() = line;
            }
        }
    })
}

struct Tunnel<'a> {
    serial: &'a str,
    scid: String,
    jar: String,
    pid_file: String,
    port: Option<u16>,
    server: Option<Child>,
    log: Arc<Mutex<String>>,
}

impl<'a> Tunnel<'a> {
    fn open(serial: &'a str, shared: &Shared) -> io::Result<Self> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let scid = format!(
            "{:08x}",
            (std::process::id().wrapping_mul(65537).wrapping_add(id)) & 0x7fff_ffff
        );
        let path = format!("/data/local/tmp/ras-preview-{scid}");
        let mut tunnel = Self {
            serial,
            scid: scid.clone(),
            jar: format!("{path}.jar"),
            pid_file: format!("{path}.pid"),
            port: None,
            server: None,
            log: Arc::new(Mutex::new(String::new())),
        };

        checked_output(
            adb(serial)
                .arg("push")
                .arg(crate::tool("scrcpy-server"))
                .arg(&tunnel.jar),
        )?;
        if shared.stopped() {
            return Err(io::Error::other("Stopped"));
        }

        let port = checked_output(adb(serial).args([
            "forward",
            "tcp:0",
            &format!("localabstract:scrcpy_{scid}"),
        ]))?;
        tunnel.port = Some(port.parse().map_err(io::Error::other)?);

        let remote = format!(
            "echo $$ > {}; CLASSPATH={} exec app_process / com.genymobile.scrcpy.Server {VERSION} scid={scid} tunnel_forward=true video=true audio=false control=false cleanup=false power_on=false raw_stream=true send_dummy_byte=true video_codec=h264 max_size=384 max_fps=10 video_bit_rate=350000",
            tunnel.pid_file, tunnel.jar
        );
        let mut server = adb(serial)
            .args(["shell", "-T", &remote])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        capture_log(server.stdout.take().unwrap(), tunnel.log.clone());
        capture_log(server.stderr.take().unwrap(), tunnel.log.clone());
        tunnel.server = Some(server);
        Ok(tunnel)
    }

    fn connect(&mut self, shared: &Shared) -> io::Result<TcpStream> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !shared.stopped() && Instant::now() < deadline {
            if self.server.as_mut().unwrap().try_wait()?.is_some() {
                return Err(io::Error::other(format!(
                    "Server exited: {}",
                    self.log.lock().unwrap()
                )));
            }
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", self.port.unwrap())) {
                stream.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut dummy = [0xff];
                if stream.read_exact(&mut dummy).is_ok() && dummy == [0] {
                    stream.set_read_timeout(None)?;
                    return Ok(stream);
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(io::Error::other(format!(
            "Could not connect to server: {}",
            self.log.lock().unwrap()
        )))
    }
}

impl Drop for Tunnel<'_> {
    fn drop(&mut self) {
        if let Some(port) = self.port {
            let _ = adb(self.serial)
                .args(["forward", "--remove", &format!("tcp:{port}")])
                .output();
        }
        if let Some(server) = self.server.as_mut() {
            let _ = server.kill();
            let _ = server.wait();
        }
        // Kill only this server, if it is still running with our session id.
        let cleanup = format!(
            "pid=$(cat {} 2>/dev/null); case \"$pid\" in ''|*[!0-9]*) ;; *) if tr '\\000' ' ' < /proc/$pid/cmdline 2>/dev/null | grep -Fq 'scid={}'; then kill \"$pid\"; fi ;; esac; rm -f {} {}",
            self.pid_file, self.scid, self.jar, self.pid_file
        );
        let _ = adb(self.serial).args(["shell", "-T", &cleanup]).output();
    }
}

fn run(serial: &str, shared: &Arc<Shared>, gpu: bool) -> io::Result<()> {
    let mut tunnel = Tunnel::open(serial, shared)?;
    let socket = tunnel.connect(shared)?;
    if shared.stopped() {
        return Ok(());
    }
    decode(socket, shared, gpu, serial)
}

fn decoder_command(gpu: bool) -> Command {
    let mut command = Command::new(crate::tool("ffmpeg"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-threads",
        "1",
    ]);
    if gpu {
        command.args(["-hwaccel", "d3d11va"]);
    }
    command
        .args([
            "-flags",
            "low_delay",
            "-probesize",
            "2048",
            "-analyzeduration",
            "100000",
            "-f",
            "h264",
            "-i",
            "pipe:0",
            "-an",
            "-filter_threads",
            "1",
            "-vf",
            "scale=216:384:force_original_aspect_ratio=decrease,pad=216:384:(ow-iw)/2:(oh-ih)/2",
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "rgb24",
            "-threads",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn decode(socket: TcpStream, shared: &Arc<Shared>, gpu: bool, serial: &str) -> io::Result<()> {
    let shutdown = socket.try_clone()?;
    let mut child = decoder_command(gpu).spawn()?;
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    let log = Arc::new(Mutex::new(String::new()));
    let logs = capture_log(child.stderr.take().unwrap(), log.clone());
    let feeder = thread::spawn(move || {
        let _ = io::copy(&mut &socket, &mut input);
    });

    let first_frame = Arc::new(AtomicBool::new(false));
    let started = first_frame.clone();
    let worker = shared.clone();
    let dir = crate::state::dir(serial);
    let reader = thread::spawn(move || {
        let request = dir.join("preview.request");
        let mut bytes = vec![0; WIDTH * HEIGHT * 3];
        while !worker.stopped() && output.read_exact(&mut bytes).is_ok() {
            *worker.frame.lock().unwrap() = Some(ColorImage::from_rgb([WIDTH, HEIGHT], &bytes));
            // Publish only a requested fresh frame; never continuously write a device's screen to disk.
            if request.exists() {
                if let Ok(id) = std::fs::read_to_string(&request) {
                    if let Ok(id) = id.parse::<u64>() {
                        let path = dir.join(format!("shot-{id}.png"));
                        if image::save_buffer(
                            &path,
                            &bytes,
                            WIDTH as u32,
                            HEIGHT as u32,
                            image::ColorType::Rgb8,
                        )
                        .is_ok()
                            && std::fs::read_to_string(&request).ok() == Some(id.to_string())
                        {
                            let _ = std::fs::remove_file(&request);
                        }
                    }
                }
            }
            if !started.swap(true, Ordering::Relaxed) {
                worker.set_status(if gpu { "Live (GPU)" } else { "Live (CPU)" });
            }
            worker.ctx.request_repaint();
        }
    });

    let deadline = Instant::now() + Duration::from_secs(12);
    let result = loop {
        if shared.stopped() {
            break Ok(());
        }
        match child.try_wait() {
            Ok(Some(_)) => break Err(io::Error::other("Decoder exited")),
            Err(error) => break Err(error),
            Ok(None) => {}
        }
        if !first_frame.load(Ordering::Relaxed) && Instant::now() >= deadline {
            break Err(io::Error::other("Decoder did not receive a frame"));
        }
        thread::sleep(Duration::from_millis(100));
    };
    let _ = shutdown.shutdown(Shutdown::Both);
    let _ = child.kill();
    let _ = child.wait();
    let _ = feeder.join();
    let _ = reader.join();
    let _ = logs.join();

    result.map_err(|error| {
        let message = log.lock().unwrap();
        if message.is_empty() {
            error
        } else {
            io::Error::other(format!("{error}: {message}"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires an authorized ANDROID_SERIAL and scrcpy 5.1"]
    fn live_preview() {
        let serial = std::env::var("ANDROID_SERIAL").expect("Set ANDROID_SERIAL");
        for gpu in [false, true] {
            let start = Instant::now();
            let preview = Preview::start(serial.clone(), Context::default(), gpu);
            let mut received = false;
            while start.elapsed() < Duration::from_secs(30) {
                if let Some(image) = preview.frame() {
                    assert_eq!(image.size, [WIDTH, HEIGHT]);
                    received = true;
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            let status = preview.status();
            println!("{status} in {:?}", start.elapsed());
            drop(preview);
            shutdown();
            assert!(received, "{status}");
            assert_eq!(ACTIVE_WORKERS.load(Ordering::Acquire), 0);
        }
    }

    #[test]
    fn decoder_requests_matching_rgb_dimensions() {
        let command = decoder_command(false);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>();
        assert!(args
            .iter()
            .any(|arg| arg.contains(&format!("pad={WIDTH}:{HEIGHT}"))));
        assert!(args.iter().any(|arg| arg == "rgb24"));
    }
}
