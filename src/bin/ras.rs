#[path = "../adb_wire.rs"]
mod adb_wire;
#[path = "../persistent.rs"]
mod persistent;
#[path = "../bridge.rs"]
mod bridge;
#[path = "../diagnostics.rs"]
mod diagnostics;
#[path = "../inspector.rs"]
mod inspector;
#[path = "../mcp.rs"]
mod mcp;
#[path = "../state.rs"]
mod state;
#[path = "../workflow.rs"]
mod workflow;

use serde_json::{json, Value};
use std::{
    env,
    io::{self, Read},
    process::ExitCode,
};

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let tool = args.next().unwrap_or_default();
    if tool == "mcp" {
        let result = match args.next().as_deref() {
            None | Some("--stdio") => mcp::stdio(),
            Some("--http") => mcp::http(args.next().as_deref().unwrap_or("8765")),
            _ => Err("Expected --stdio or --http [port]".into()),
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(tool.as_str(), "" | "help" | "--help" | "-h") {
        println!("RustAndroidScrcpy (ras)\nras mcp --stdio | --http [port]\nras <tool> [JSON | - | --key value ...]\nras device\nras snapshot --device 192.168.1.130\nras action --type click --target Settings\nras run -  (read JSON from stdin)");
        for t in mcp::tools() {
            println!(
                "{}: {}",
                t["name"].as_str().unwrap(),
                t["description"].as_str().unwrap()
            );
        }
        return ExitCode::SUCCESS;
    }
    let result = parse(args).and_then(|a| bridge::Client::new(false).call(&tool, &a));
    match result {
        Ok(v) => {
            println!("{v}");
            if v["ok"] == false {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e) => {
            eprintln!("{}", json!({"error":e}));
            ExitCode::FAILURE
        }
    }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Value, String> {
    let mut a = json!({});
    while let Some(arg) = args.next() {
        if let Some(key) = arg.strip_prefix("--") {
            let v = args
                .next()
                .ok_or_else(|| format!("Expected --{key} value"))?;
            a[key] = match key {
                "offset" | "limit" | "duration_ms" | "timeout_ms" | "max_scrolls" | "x" | "y"
                | "max_width" | "region" | "list" | "evidence" | "steps" | "vars" | "devices"
                | "max_bytes" => serde_json::from_str(&v).map_err(|e| e.to_string())?,
                "since" if v.parse::<u64>().is_ok() => json!(v.parse::<u64>().unwrap()),
                _ => Value::String(v),
            };
        } else {
            let mut input = arg;
            if input == "-" {
                input.clear();
                io::stdin()
                    .read_to_string(&mut input)
                    .map_err(|e| e.to_string())?;
            }
            let v: Value = serde_json::from_str(input.trim_start_matches('\u{feff}'))
                .map_err(|e| e.to_string())?;
            a.as_object_mut()
                .unwrap()
                .extend(v.as_object().ok_or("Expected JSON object")?.clone());
        }
    }
    Ok(a)
}
