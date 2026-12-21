use crate::bridge::{adb, dir, shell_quote};
use image::{GenericImageView, Rgb, RgbImage};
use quick_xml::{events::Event, Reader, Writer, XmlVersion};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Output<T = Value> = Result<T, String>;
type Rect = [u32; 4]; // x, y, width, height

fn error(e: impl ToString) -> String {
    e.to_string()
}

fn required<'a>(args: &'a Value, key: &str) -> Output<&'a str> {
    args[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Expected {key}"))
}

fn number(args: &Value, key: &str, default: u32, min: u32, max: u32) -> Output<u32> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (min..=max).contains(n))
            .ok_or_else(|| format!("Expected {key} in {min}..={max}")),
    }
}

struct Node {
    attrs: BTreeMap<String, String>,
    rect: Rect,
    id: String,
    depth: usize,
}

fn bounds(s: &str) -> Option<Rect> {
    let (a, b) = s.strip_prefix('[')?.strip_suffix(']')?.split_once("][")?;
    let pair = |s: &str| {
        let (x, y) = s.split_once(',')?;
        Some((x.parse::<u32>().ok()?, y.parse::<u32>().ok()?))
    };
    let ((x, y), (r, b)) = (pair(a)?, pair(b)?);
    (x < r && y < b && r <= 65536 && b <= 65536).then(|| [x, y, r - x, b - y])
}

impl Node {
    fn get(&self, key: &str) -> &str {
        self.attrs.get(key).map(String::as_str).unwrap_or_default()
    }
    fn flag(&self, k: &str) -> bool {
        self.get(k) == "true"
    }
    fn interactive(&self) -> bool {
        [
            "clickable",
            "checkable",
            "scrollable",
            "long-clickable",
            "focusable",
        ]
        .iter()
        .any(|k| self.flag(k))
    }
    fn meaningful(&self) -> bool {
        self.interactive() || !self.get("text").is_empty() || !self.get("content-desc").is_empty()
    }
    fn line(&self, mode: &str) -> String {
        let class = self.get("class").rsplit('.').next().unwrap_or_default();
        let mut s = format!("[{}] {class}", self.id);
        let text = self.get("text");
        let desc = self.get("content-desc");
        if !text.is_empty() {
            s.push_str(&format!(" {text:?}"));
        }
        if !desc.is_empty() && desc != text {
            s.push_str(&format!(" {desc:?}"));
        }
        if mode == "normal" || (text.is_empty() && desc.is_empty()) {
            let id = self.get("resource-id");
            if !id.is_empty() {
                s.push_str(&format!(" #{id}"));
            }
        }
        for (key, label) in [
            ("checked", "checked"),
            ("selected", "selected"),
            ("scrollable", "scroll"),
            ("focused", "focused"),
        ] {
            if self.flag(key) {
                s.push(' ');
                s.push_str(label);
            }
        }
        if self.flag("clickable") && !class.ends_with("Button") {
            s.push_str(" tap");
        }
        if self.get("enabled") == "false" {
            s.push_str(" disabled");
        }
        if mode == "normal" {
            s = format!("{}{}", "  ".repeat(self.depth.min(20)), s);
        }
        s
    }
}

struct Screen {
    nodes: Vec<Node>,
    bytes: usize,
    xml: String,
    backend: &'static str,
}

fn parse(serial: &str, xml: &str, raw: bool) -> Output<Screen> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::new());
    let mut nodes = Vec::new();
    let mut depth = 0usize;
    let mut hierarchy = false;
    loop {
        let mut event = reader.read_event().map_err(error)?;
        match &mut event {
            Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"node" => {
                let mut attrs = BTreeMap::new();
                for item in tag.attributes() {
                    let item = item.map_err(error)?;
                    let key = std::str::from_utf8(item.key.as_ref())
                        .map_err(error)?
                        .to_owned();
                    let value = item
                        .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
                        .map_err(error)?
                        .into_owned();
                    attrs.insert(key, value);
                }
                if attrs.get("password").is_some_and(|v| v == "true") {
                    for key in ["text", "content-desc", "hint", "hint-text"] {
                        if let Some(value) = attrs.get_mut(key) {
                            value.clear();
                        }
                    }
                    if raw {
                        tag.clear_attributes();
                        for (key, value) in &attrs {
                            tag.push_attribute((key.as_str(), value.as_str()));
                        }
                    }
                }
                if let Some(rect) = attrs.get("bounds").and_then(|s| bounds(s)) {
                    // Recompute identity on every action, never reuse a cached tap coordinate.
                    let mut hash = DefaultHasher::new();
                    (serial, &attrs).hash(&mut hash);
                    let id = format!("e{:012}", hash.finish() % 1_000_000_000_000);
                    nodes.push(Node {
                        attrs,
                        rect,
                        id,
                        depth: depth.saturating_sub(1),
                    });
                }
            }
            Event::Start(tag) if tag.name().as_ref() == b"hierarchy" => hierarchy = true,
            Event::Eof => break,
            _ => {}
        }
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        if raw {
            writer.write_event(event).map_err(error)?;
        }
    }
    if !hierarchy || depth != 0 {
        return Err("Incomplete hierarchy; try screenshot".into());
    }
    Ok(Screen {
        nodes,
        bytes: xml.len(),
        xml: String::from_utf8(writer.into_inner()).map_err(error)?,
        backend: "basic",
    })
}

fn read_persistent(serial: &str, raw: bool) -> Output<Screen> {
    let data = crate::persistent::snapshot(serial)?;
    let mut ui = parse(serial, std::str::from_utf8(&data).map_err(error)?, raw)?;
    ui.backend = "persistent";
    Ok(ui)
}

fn screen(serial: &str, args: &Value) -> Output<Screen> {
    let configured = std::env::var("RAS_UI_BACKEND").unwrap_or_else(|_| "auto".into());
    let backend = args["backend"].as_str().unwrap_or(&configured);
    let raw = args["mode"] == "raw";
    if backend == "persistent" {
        return read_persistent(serial, raw);
    }
    if backend == "auto" {
        // Avoid repeating a failed helper launch on every poll of a wait or batch.
        thread_local! {
            static FAILED: std::cell::RefCell<Option<(String,Instant)>> = const {std::cell::RefCell::new(None)};
        }
        let retry = FAILED.with(|last| {
            last.borrow().as_ref().is_none_or(|(device, time)| {
                device != serial || time.elapsed() >= Duration::from_secs(30)
            })
        });
        if retry {
            if let Ok(ui) = read_persistent(serial, raw) {
                return Ok(ui);
            }
            FAILED.set(Some((serial.into(), Instant::now())));
            crate::bridge::check(serial)?;
        }
    }
    // Android allows a single UiAutomation owner. Release ours before running another backend.
    let data = match backend {
        "basic" | "auto" => {
            crate::persistent::stop(serial).map_err(error)?;
            let cmd = r#"f=$(mktemp /data/local/tmp/ras.XXXXXX) || exit 1; trap 'rm -f "$f"' EXIT; uiautomator dump "$f" >/dev/null && cat "$f""#;
            adb(serial, &["shell", cmd])?
        }
        "uia2" => {
            crate::persistent::stop(serial).map_err(error)?;
            // An already running openatx uiautomator2 server on the phone, no network listener on the PC.
            let body =
                r#"{"jsonrpc":"2.0","id":1,"method":"dumpWindowHierarchy","params":[false,50]}"#;
            let request=format!("POST /jsonrpc/0 HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len());
            let cmd = format!(
                "printf %s {} | toybox timeout 8 toybox nc -w 5 127.0.0.1 9008",
                shell_quote(&request)
            );
            let data = adb(serial, &["shell", &cmd])?;
            let response = std::str::from_utf8(&data).map_err(error)?;
            let value: Value =
                serde_json::from_str(response.split_once("\r\n\r\n").ok_or("No UIA2 response")?.1)
                    .map_err(error)?;
            required(&value, "result")?.as_bytes().to_vec()
        }
        _ => return Err("Expected auto, persistent, basic or uia2 backend".into()),
    };
    let mut ui = parse(serial, std::str::from_utf8(&data).map_err(error)?, raw)?;
    if backend == "uia2" {
        ui.backend = "uia2";
    }
    Ok(ui)
}

fn select<'a>(nodes: &'a [Node], args: &Value) -> Output<Option<&'a Node>> {
    if args.get("ref").is_some() && args.get("target").is_some() {
        return Err("Choose ref or target".into());
    }
    let by_ref = args.get("ref").is_some();
    let key = required(args, if by_ref { "ref" } else { "target" })?;
    let mut matches = nodes.iter().filter(|node| {
        if by_ref {
            return node.id == key;
        }
        ["resource-id", "content-desc", "text"]
            .iter()
            .any(|k| node.get(k) == key)
    });
    let first = matches.next();
    if matches.next().is_some() {
        return Err("Ambiguous target; use a unique ref".into());
    }
    Ok(first)
}

fn snapshot(serial: &str, args: &Value) -> Output {
    let mode = args["mode"].as_str().unwrap_or("compact");
    if mode == "visual" {
        return screenshot(serial, args);
    }
    let limit = number(args, "limit", 80, 1, 1000)? as usize;
    let offset = number(args, "offset", 0, 0, 100000)? as usize;
    let ui = screen(serial, args)?;
    let mut result = json!({"raw_bytes":ui.bytes, "backend":ui.backend});
    if mode == "raw" {
        result["xml"] = json!(ui.xml);
        return Ok(result);
    }
    if !matches!(mode, "compact" | "minimal" | "normal" | "full" | "delta") {
        return Err("Unknown snapshot mode".into());
    }
    let visible: Vec<_> = ui
        .nodes
        .iter()
        .filter(|n| match mode {
            "minimal" => n.interactive(),
            "normal" | "full" => true,
            _ => n.meaningful(),
        })
        .collect();
    if let Some(first) = ui.nodes.first() {
        result["package"] = json!(first.get("package"));
    }
    let mut total = visible.len();
    let page = visible.iter().skip(offset).take(limit);
    if mode == "full" {
        result["nodes"] = Value::Array(
            page.map(|n| json!({"ref":n.id,"depth":n.depth,"attributes":n.attrs}))
                .collect(),
        );
    } else {
        let lines = if matches!(mode, "delta" | "compact") {
            let path = dir(serial).join("ui-refs.json");
            let before: Vec<String> = fs::read(&path)
                .ok()
                .and_then(|s| serde_json::from_slice(&s).ok())
                .unwrap_or_default();
            let ids: Vec<_> = visible.iter().map(|n| n.id.as_str()).collect();
            let lines = if mode == "delta" {
                let old: HashSet<_> = before.iter().map(String::as_str).collect();
                let new: HashSet<_> = ids.iter().copied().collect();
                let mut diff: Vec<_> = before
                    .iter()
                    .filter(|s| !new.contains(s.as_str()))
                    .map(|s| format!("- [{s}]"))
                    .collect();
                diff.extend(
                    visible
                        .iter()
                        .filter(|n| !old.contains(n.id.as_str()))
                        .map(|n| format!("+ {}", n.line(mode))),
                );
                total = diff.len();
                diff.into_iter()
                    .skip(offset)
                    .take(limit)
                    .collect::<Vec<_>>()
            } else {
                page.map(|n| n.line(mode)).collect()
            };
            if mode == "compact" || offset + limit >= total {
                fs::write(path, serde_json::to_vec(&ids).map_err(error)?).map_err(error)?;
            }
            lines
        } else {
            page.map(|n| n.line(mode)).collect()
        };
        result["ui"] = json!(lines.join("\n"));
    }
    result["total"] = json!(total);
    if offset + limit < total {
        result["next_offset"] = json!(offset + limit);
    }
    if visible.is_empty() {
        result["hint"] = json!("Try screenshot mode ocr or standard");
    }
    Ok(result)
}

fn dimensions(serial: &str) -> Output<(u32, u32)> {
    if let Ok(data) = adb(
        serial,
        &["shell", "dumpsys window displays | grep -m 1 ' cur='"],
    ) {
        let text = String::from_utf8_lossy(&data);
        if let Some((w, h)) = text
            .split_whitespace()
            .find_map(|s| s.strip_prefix("cur=")?.split_once('x'))
        {
            if let (Ok(w @ 1..=65536), Ok(h @ 1..=65536)) = (w.parse(), h.parse()) {
                return Ok((w, h));
            }
        }
    }
    let data = adb(serial, &["exec-out", "screencap", "-p"])?;
    image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(error)
}

fn swipe(serial: &str, args: &Value) -> Output<()> {
    let ms = number(args, "duration_ms", 350, 50, 10000)?;
    let (w, h) = dimensions(serial)?;
    let (x, y) = (w / 2, h / 2);
    let (a, b, c, d) = match args["direction"].as_str().unwrap_or("up") {
        "up" => (x, h * 3 / 4, x, h / 4),
        "down" => (x, h / 4, x, h * 3 / 4),
        "left" => (w * 3 / 4, y, w / 4, y),
        "right" => (w / 4, y, w * 3 / 4, y),
        _ => return Err("Expected up, down, left or right".into()),
    };
    crate::bridge::check(serial)?;
    adb(
        serial,
        &["shell", &format!("input swipe {a} {b} {c} {d} {ms}")],
    )?;
    Ok(())
}

fn wait(serial: &str, args: &Value) -> Output {
    let timeout = Duration::from_millis(number(args, "timeout_ms", 10000, 0, 120000)? as u64);
    let start = Instant::now();
    let mut previous = Vec::new();
    loop {
        crate::bridge::check(serial)?;
        let ui = screen(serial, args)?;
        let condition = args["condition"].as_str().unwrap_or("visible");
        let met = match condition {
            "visible" | "screen" => select(&ui.nodes, args)?.is_some(),
            "gone" => select(&ui.nodes, args)?.is_none(),
            "idle" => {
                let ids: Vec<_> = ui.nodes.into_iter().map(|n| n.id).collect();
                let same = !ids.is_empty() && previous == ids;
                previous = ids;
                same
            }
            _ => return Err("Expected visible, gone, idle or screen".into()),
        };
        if met {
            return Ok(json!({"ok":true,"elapsed_ms":start.elapsed().as_millis()}));
        }
        if start.elapsed() >= timeout {
            return Err(format!("Timeout waiting for {condition}"));
        }
        let interval = if ui.backend == "persistent" && condition != "idle" {
            80
        } else {
            250
        };
        thread::sleep(Duration::from_millis(interval).min(timeout.saturating_sub(start.elapsed())));
    }
}

fn fill(serial: &str, args: &Value, node: &Node, x: u32, y: u32) -> Output {
    if !node.get("class").ends_with("EditText") && !node.flag("editable") {
        return Err("Not an editable field".into());
    }
    let text = required(args, "text")?;
    if text.len() > 4096 {
        return Err("Input exceeds 4096 bytes".into());
    }
    let send = match args["ime"].as_str().unwrap_or("basic") {
        "basic" => {
            if text.contains("%s") || !text.bytes().all(|c| c == b' ' || c.is_ascii_graphic()) {
                return Err(
                    "Use printable ASCII without literal %s, or enable ADB Keyboard".into(),
                );
            }
            format!("input text {}", shell_quote(&text.replace(' ', "%s")))
        }
        "adbkeyboard" => {
            use base64::Engine;
            let ime = adb(
                serial,
                &["shell", "settings", "get", "secure", "default_input_method"],
            )?;
            if !String::from_utf8_lossy(&ime)
                .trim()
                .starts_with("com.android.adbkeyboard/")
            {
                return Err("Select ADB Keyboard on Android first".into());
            }
            let encoded = base64::engine::general_purpose::STANDARD.encode(text);
            format!("am broadcast -a ADB_INPUT_B64 --es msg {encoded} -p com.android.adbkeyboard")
        }
        _ => return Err("Expected basic or adbkeyboard IME".into()),
    };
    crate::bridge::check(serial)?;
    adb(serial, &["shell", &format!("input tap {x} {y}")])?;
    let ui = screen(serial, args)?;
    if !ui.nodes.iter().any(|n| {
        n.flag("focused")
            && ["class", "package", "resource-id", "password"]
                .iter()
                .all(|k| n.get(k) == node.get(k))
            && (!node.get("resource-id").is_empty() || node.rect == n.rect)
    }) {
        return Err("Cannot confirm focus on requested field".into());
    }
    crate::bridge::check(serial)?;
    let cmd = format!("input keycombination KEYCODE_CTRL_LEFT KEYCODE_A && {send}");
    crate::bridge::input(serial, &cmd).map_err(|_| "Text input failed")?;
    Ok(json!({"ok":true}))
}

fn action(serial: &str, args: &Value) -> Output {
    let kind = required(args, "type")?;
    match kind {
        "key" => {
            let key = required(args, "key")?;
            if key.len() > 64 || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return Err("Invalid Android key code".into());
            }
            adb(serial, &["shell", "input", "keyevent", key])?;
        }
        "swipe" => swipe(serial, args)?,
        "scroll_until_found" => {
            let max = number(args, "max_scrolls", 5, 0, 30)?;
            for i in 0..=max {
                crate::bridge::check(serial)?;
                if let Some(n) = select(&screen(serial, args)?.nodes, args)? {
                    return Ok(json!({"ref":n.id,"scrolls":i}));
                }
                if i == max {
                    return Err("Target missing after scrolling".into());
                }
                swipe(serial, args)?;
            }
        }
        "assert_text" => {
            let text = required(args, "text")?;
            let ui = screen(serial, args)?;
            let has =
                |n: &Node| n.get("text").contains(text) || n.get("content-desc").contains(text);
            let ok = if args.get("target").is_some() || args.get("ref").is_some() {
                select(&ui.nodes, args)?.is_some_and(has)
            } else {
                ui.nodes.iter().any(has)
            };
            if !ok {
                return Err("Expected text missing".into());
            }
        }
        "click_ocr" | "click_template" | "assert_template" => {
            let png = adb(serial, &["exec-out", "screencap", "-p"])?;
            let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
                .map_err(error)?
                .into_rgb8();
            let (x, y) = if kind == "click_ocr" {
                let target = required(args, "target")?;
                let lines = ocr(&image).map_err(error)?;
                let mut hits = lines["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|line| line[0] == target);
                let hit = hits.next().ok_or("No exact OCR line")?;
                if hits.next().is_some() {
                    return Err("Multiple OCR matches".into());
                }
                (
                    hit[1].as_u64().unwrap() as u32,
                    hit[2].as_u64().unwrap() as u32,
                )
            } else {
                let name = required(args, "template")?;
                name.strip_prefix("shot-")
                    .and_then(|id| id.strip_suffix(".png"))
                    .and_then(|id| id.parse::<u128>().ok())
                    .ok_or("Expected shot-<number>.png crop from this device")?;
                let crop = image::open(dir(serial).join(name))
                    .map_err(error)?
                    .into_rgb8();
                locate(&image, &crop)?
            };
            if kind != "assert_template" {
                crate::bridge::check(serial)?;
                adb(serial, &["shell", &format!("input tap {x} {y}")])?;
            }
            return Ok(json!({"ok":true,"x":x,"y":y}));
        }
        "click" | "click_if_exists" | "assert_visible" | "long_press" | "fill" => {
            let (x, y) = if args.get("x").is_some() || args.get("y").is_some() {
                if !matches!(kind, "click" | "long_press")
                    || args.get("ref").is_some()
                    || args.get("target").is_some()
                {
                    return Err("Coordinates only for explicit click or long_press".into());
                }
                let (w, h) = dimensions(serial)?;
                let x = number(args, "x", w, 0, w - 1)?;
                let y = number(args, "y", h, 0, h - 1)?;
                if x >= w || y >= h {
                    return Err("Both x and y required".into());
                }
                (x, y)
            } else {
                let ui = screen(serial, args)?;
                let Some(node) = select(&ui.nodes, args)? else {
                    if kind == "click_if_exists" && args.get("ref").is_none() {
                        return Ok(json!({"skipped":true}));
                    }
                    return Err("Missing or stale element; take a new snapshot".into());
                };
                if kind == "assert_visible" {
                    return Ok(json!({"ok":true}));
                }
                if node.get("enabled") == "false" {
                    return Err("Disabled element".into());
                }
                let [x, y, w, h] = node.rect;
                if kind == "fill" {
                    return fill(serial, args, node, x + w / 2, y + h / 2);
                }
                (x + w / 2, y + h / 2)
            };
            let cmd = match kind {
                "long_press" => format!(
                    "input swipe {x} {y} {x} {y} {}",
                    number(args, "duration_ms", 800, 100, 10000)?
                ),
                _ => format!("input tap {x} {y}"),
            };
            crate::bridge::check(serial)?;
            adb(serial, &["shell", &cmd])?;
        }
        _ => return Err("Unknown action type".into()),
    }
    Ok(json!({"ok":true}))
}

// Exact matching only. Never guess when a template is duplicated or rescaled.
fn locate(image: &RgbImage, crop: &RgbImage) -> Output<(u32, u32)> {
    let (w, h) = crop.dimensions();
    if w < 3 || h < 3 || w > image.width() || h > image.height() {
        return Err("Expected an unscaled crop of at least 3x3".into());
    }
    let mut found = None;
    // Icons often have the same background at the center and corners. Check an edge first.
    let edge = crop
        .enumerate_pixels()
        .find(|(x, y, p)| *x > 0 && *p != crop.get_pixel(x - 1, *y));
    let stride = image.width() as usize * 3;
    let row = w as usize * 3;
    let mut compared = 0usize;
    for y in 0..=image.height() - h {
        for x in 0..=image.width() - w {
            if let Some((dx, dy, p)) = edge {
                if image.get_pixel(x + dx, y + dy) != p
                    || image.get_pixel(x + dx - 1, y + dy) != crop.get_pixel(dx - 1, dy)
                {
                    continue;
                }
            }
            if image.get_pixel(x + w / 2, y + h / 2) != crop.get_pixel(w / 2, h / 2)
                || image.get_pixel(x, y) != crop.get_pixel(0, 0)
            {
                continue;
            }
            let start = y as usize * stride + x as usize * 3;
            let mut matched = true;
            for (i, pattern) in crop.as_raw().chunks_exact(row).enumerate() {
                compared += row;
                if compared > 512 * 1024 * 1024 {
                    return Err("Choose a more distinctive crop".into());
                }
                let offset = start + i * stride;
                if &image.as_raw()[offset..offset + row] != pattern {
                    matched = false;
                    break;
                }
            }
            if matched && found.replace((x + w / 2, y + h / 2)).is_some() {
                return Err("Ambiguous template".into());
            }
        }
    }
    found.ok_or("Template not found".into())
}

fn changes(a: &RgbImage, b: &RgbImage) -> Option<Rect> {
    let (w, h) = a.dimensions();
    if (w, h) != b.dimensions() {
        return Some([0, 0, w, h]);
    }
    let (mut x1, mut y1, mut x2, mut y2) = (w, h, 0, 0);
    for (x, y, pixel) in a.enumerate_pixels() {
        if pixel != b.get_pixel(x, y) {
            x1 = x1.min(x);
            y1 = y1.min(y);
            x2 = x2.max(x + 1);
            y2 = y2.max(y + 1);
        }
    }
    (x1 < x2).then(|| [x1, y1, x2 - x1, y2 - y1])
}

fn inside([x, y, w, h]: Rect, (width, height): (u32, u32)) -> bool {
    x < width && y < height && w > 0 && h > 0 && w <= width - x && h <= height - y
}

fn mark(image: &mut RgbImage, [x, y, w, h]: Rect, index: usize) {
    let color = Rgb([240, 40, 30]);
    for i in x..x + w {
        image.put_pixel(i, y, color);
        image.put_pixel(i, y + h - 1, color);
    }
    for i in y..y + h {
        image.put_pixel(x, i, color);
        image.put_pixel(x + w - 1, i, color);
    }
    let digits = [
        0b111_101_101_101_111,
        0b010_110_010_010_111,
        0b111_001_111_100_111,
        0b111_001_111_001_111,
        0b101_101_111_001_001,
        0b111_100_111_001_111,
        0b111_100_111_101_111,
        0b111_001_001_001_001,
        0b111_101_111_101_111,
        0b111_101_111_001_111,
    ];
    for (i, digit) in index.to_string().bytes().enumerate() {
        let left = x + i as u32 * 16;
        for dy in 0..24 {
            for dx in 0..16 {
                let mask = digits[(digit - b'0') as usize];
                let lit = dx < 12 && dy < 20 && mask & (1 << (14 - 3 * (dy / 4) - dx / 4)) != 0;
                if left + dx < image.width() && y + dy < image.height() {
                    image.put_pixel(left + dx, y + dy, if lit { Rgb([255; 3]) } else { color });
                }
            }
        }
    }
}

fn ocr(image: &RgbImage) -> windows::core::Result<Value> {
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
    };
    let mut pixels = image::DynamicImage::ImageRgb8(image.clone()).into_rgba8();
    for p in pixels.pixels_mut() {
        p.0.swap(0, 2);
    }
    let data = DataWriter::new()?;
    data.WriteBytes(pixels.as_raw())?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &data.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        image.width() as i32,
        image.height() as i32,
    )?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let recognized = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = Vec::new();
    for line in recognized.Lines()? {
        let mut x = image.width();
        let mut y = image.height();
        let mut right = 0;
        let mut bottom = 0;
        for word in line.Words()? {
            let rect = word.BoundingRect()?;
            x = x.min(rect.X as u32);
            y = y.min(rect.Y as u32);
            right = right.max((rect.X + rect.Width) as u32);
            bottom = bottom.max((rect.Y + rect.Height) as u32);
        }
        lines.push(json!([
            line.Text()?.to_string(),
            (x + right) / 2,
            (y + bottom) / 2
        ]));
    }
    Ok(json!({"lines":lines}))
}

fn screenshot(serial: &str, args: &Value) -> Output {
    let mode = args["mode"].as_str().unwrap_or("original");
    let default = match mode {
        "thumbnail" => 384,
        "standard" => 720,
        "hd" => 1440,
        "original" | "element" | "region" | "annotated" | "visual" | "diff" | "ocr" => 0,
        _ => return Err("Unknown screenshot mode".into()),
    };
    let max = number(args, "max_width", default, 1, 8192)?;
    let annotated = matches!(mode, "annotated" | "visual");
    let element = mode == "element" || args.get("ref").is_some() || args.get("target").is_some();
    let region = mode == "region" || args.get("region").is_some();
    if [annotated, element, region, mode == "diff"]
        .into_iter()
        .filter(|b| *b)
        .count()
        > 1
    {
        return Err("Choose one of annotated, element, region, diff".into());
    }
    let mut rect = None;
    let mut nodes = Vec::new();
    if element || annotated {
        nodes = screen(serial, args)?.nodes;
        if element {
            rect = Some(
                select(&nodes, args)?
                    .ok_or("Missing or stale element")?
                    .rect,
            );
        }
    }
    if region {
        rect = Some(
            serde_json::from_value::<Rect>(args["region"].clone())
                .map_err(|_| "Expected region [x,y,width,height]")?,
        );
    }
    let data = adb(serial, &["exec-out", "screencap", "-p"])?;
    let mut image = image::load_from_memory_with_format(&data, image::ImageFormat::Png)
        .map_err(error)?
        .into_rgb8();
    let mut result = json!({"raw_bytes":data.len(),"screen":image.dimensions()});
    if mode == "diff" {
        let baseline = dir(serial).join("baseline.png");
        if baseline.exists() {
            let previous = image::open(&baseline).map_err(error)?.into_rgb8();
            rect = changes(&image, &previous);
            if rect.is_none() {
                result["changed"] = json!(false);
                return Ok(result);
            }
            result["changed"] = json!(true);
        } else {
            result["baseline"] = json!(true);
        }
        fs::write(baseline, &data).map_err(error)?;
    }
    if let Some(r @ [x, y, w, h]) = rect {
        if !inside(r, image.dimensions()) {
            return Err("Region outside current screen".into());
        }
        image = image.view(x, y, w, h).to_image();
        result["region"] = json!(r);
    }
    if mode == "ocr" {
        let lines = ocr(&image)
            .map_err(|e| format!("Windows OCR requires an installed OCR language: {e}"))?;
        result["lines"] = lines["lines"].clone();
        return Ok(result);
    }
    if annotated {
        let mut refs = Vec::new();
        for node in nodes.iter().filter(|n| n.interactive()) {
            if inside(node.rect, image.dimensions()) {
                refs.push(&node.id);
                mark(&mut image, node.rect, refs.len());
            }
        }
        result["refs"] = json!(refs);
    }
    if max > 0 && max < image.width() {
        let h = ((image.height() as u64 * max as u64 / image.width() as u64) as u32).max(1);
        image = image::imageops::thumbnail(&image, max, h);
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(error)?
        .as_nanos();
    let path = dir(serial).join(format!("shot-{stamp}.png"));
    if rect.is_none()
        && !annotated
        && (max == 0 || max >= result["screen"][0].as_u64().unwrap() as u32)
    {
        fs::write(&path, data).map_err(error)?;
    } else {
        image.save(&path).map_err(error)?;
    }
    result["path"] = json!(path);
    result["width"] = json!(image.width());
    result["height"] = json!(image.height());
    Ok(result)
}

pub fn call(serial: &str, tool: &str, args: &Value) -> Output {
    match tool {
        "snapshot" => snapshot(serial, args),
        "action" => action(serial, args),
        "wait" => wait(serial, args),
        "screenshot" => screenshot(serial, args),
        _ => Err("Unknown inspector tool".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const XML: &str = r#"<hierarchy><node class="android.widget.Button" clickable="true" text="A &amp; B" bounds="[10,20][30,60]" resource-id="p:id/send"/><node class="android.widget.EditText" password="true" text="secret1" content-desc="secret2" bounds="[0,0][2,2]"/></hierarchy>"#;

    #[test]
    fn inspect_redact_and_revalidate() {
        let ui = parse("a", XML, true).unwrap();
        assert!(!ui.xml.contains("secret"));
        let n = select(&ui.nodes, &json!({"target":"p:id/send"}))
            .unwrap()
            .unwrap();
        assert_eq!(n.rect, [10, 20, 20, 40]);
        assert!(n.line("compact").contains("A & B"));
        assert!(n.interactive());
        let reference = json!({"ref":n.id});
        let same = parse("a", &ui.xml, false).unwrap();
        assert!(select(&same.nodes, &reference).unwrap().is_some());
        let moved = parse("a", &XML.replace("30,60", "35,60"), false).unwrap();
        assert!(select(&moved.nodes, &reference).unwrap().is_none());
        let other = parse("b", XML, false).unwrap();
        assert!(select(&other.nodes, &reference).unwrap().is_none());
        let duplicated = parse(
            "a",
            &XML.replace("password=\"true\"", "resource-id=\"p:id/send\""),
            false,
        )
        .unwrap();
        assert!(select(&duplicated.nodes, &json!({"target":"p:id/send"})).is_err());
        assert!(parse("a", "<hierarchy><node/>", false).is_err());
        assert!(action("a", &json!({"type":"key","key":"ENTER;echo"})).is_err());
    }

    #[test]
    fn image_boundaries_and_diff() {
        let a = RgbImage::new(30, 20);
        let mut b = a.clone();
        assert_eq!(changes(&a, &b), None);
        assert!(!inside([1, 2, u32::MAX, 3], a.dimensions()));
        assert!(inside([29, 19, 1, 1], a.dimensions()));
        mark(&mut b, [29, 19, 1, 1], 10);
        let crop = b.view(27, 17, 3, 3).to_image();
        assert_eq!(locate(&b, &crop).unwrap(), (28, 18));
        assert!(locate(&a, &crop).is_err());
        assert!(locate(&a, &RgbImage::new(3, 3)).is_err());
        assert_eq!(changes(&a, &b), Some([29, 19, 1, 1]));
        mark(&mut b, [0, 0, 10, 9], 123);
        assert_eq!(changes(&a, &b), Some([0, 0, 30, 20]));
        assert!(bounds("[1,1][1,2]").is_none());
    }
}
