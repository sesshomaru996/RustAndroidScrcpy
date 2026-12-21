use crate::bridge::Client;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, BufRead, Read, Write},
};

pub fn tools() -> Vec<Value> {
    [
 ("device","list (default), select device by serial/IP, or connect endpoint IP:port.","action endpoint"),
 ("app","current; list by query; info/launch/stop by package; install local APK by path (developer).","action package query path offset"),
 ("snapshot","Read UI. mode compact (default), minimal, normal, delta, full, raw or visual. backend auto (persistent then basic), persistent, basic, uia2 or webview (developer + package).","mode backend package limit offset inline"),
 ("action","type click, click_ocr, click_template, assert_template, long_press, click_if_exists, fill, swipe, key, scroll_until_found, assert_visible, assert_text. Use ref or exact target. fill text or secret.","type ref target template x y text secret key direction duration_ms max_scrolls backend ime"),
 ("wait","condition visible/gone/idle/screen/log, exact target or ref.","condition target ref timeout_ms backend since package level"),
 ("screenshot","mode preview, thumbnail, standard, hd, original, element, region [x,y,w,h], annotated, diff, ocr. inline=true for image.","mode ref target region max_width backend inline"),
 ("logs","Grouped logcat. since seconds, last_action or action ID; level warn by default; detail full for more.","package since level limit detail"),
 ("debug","Capture diagnostic bundle with log summary.","package since level limit detail"),
 ("performance","Process CPU, memory, graphics and battery by package.","package"),
 ("run","Batch steps [{tool,...args}], optional save, replay by name, vars, list=true, record start/stop/cancel. evidence on failure.","steps name save vars list record package evidence devices"),
 ("files","Developer: list/push/pull under /sdcard/. Push overwrites.","action remote path"),
 ("session","status, resume, history, release lease, inspector_stop to free Android UiAutomation, read text artifact by filename and byte offset.","action name offset"),
 ].into_iter().map(|(name,description,fields)|{
 let mut properties=json!({"device":{"type":"string"},"max_bytes":{"type":"integer","minimum":512}});
 for key in fields.split_whitespace(){
 properties[key]=match key{
 "region"=>json!({"type":"array","items":{"type":"integer"},"minItems":4,"maxItems":4}),
 "steps"=>json!({"type":"array","items":{"type":"object"}}),
 "devices"=>json!({"type":"array","items":{"type":"string"}}),
 "vars"=>json!({"type":"object"}),
 "since"=>json!({"type":["integer","string"]}),
 "inline"|"evidence"|"list"=>json!({"type":"boolean"}),
 "limit"|"offset"|"x"|"y"|"max_scrolls"|"duration_ms"|"max_width"|"timeout_ms"=>json!({"type":"integer"}),
 _=>json!({"type":"string"})
 }
 }
 json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"additionalProperties":false}})
 }).collect()
}
fn dispatch(client: &mut Client, req: Value) -> Option<Value> {
    let id = &req["id"];
    let error =
        |code, msg: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}});
    if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
        return Some(error(-32600, "Invalid request"));
    }
    req.get("id")?;
    let p = &req["params"];
    let result = match req["method"].as_str()? {
        "initialize" => {
            let version = match p["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                _ => "2025-11-25",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"RustAndroidScrcpy","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(tool) = p["name"].as_str() else {
                return Some(error(-32602, "Expected tool name"));
            };
            let empty = json!({});
            let a = p.get("arguments").unwrap_or(&empty);
            match client.call(tool, a) {
                Ok(v) => {
                    let mut content = vec![json!({"type":"text","text":v.to_string()})];
                    if (a["inline"] == true || a["mode"] == "visual")
                        && matches!(tool, "screenshot" | "snapshot")
                    {
                        if let Some(data) = v["path"].as_str().and_then(|path| fs::read(path).ok())
                        {
                            content.push(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(data)}));
                        }
                    }
                    json!({"content":content,"isError":v["ok"]==false})
                }
                Err(e) => json!({"content":[{"type":"text","text":e}],"isError":true}),
            }
        }
        _ => return Some(error(-32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn respond(client: &mut Client, input: &str) -> Option<Value> {
    match serde_json::from_str(input) {
        Ok(req) => dispatch(client, req),
        Err(_) => {
            Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}))
        }
    }
}
pub fn stdio() -> Result<(), String> {
    let mut client = Client::new(true);
    for line in io::stdin().lock().lines() {
        if let Some(value) = respond(&mut client, &line.map_err(|e| e.to_string())?) {
            writeln!(io::stdout().lock(), "{value}").map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn http(port: &str) -> Result<(), String> {
    use tiny_http::{Header, Method, Response, Server};
    let token = env::var("RAS_HTTP_TOKEN")
        .ok()
        .filter(|s| s.len() >= 32 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("Set RAS_HTTP_TOKEN (at least 32 random ASCII characters)")?;
    let addr = ("127.0.0.1", port.parse::<u16>().map_err(|e| e.to_string())?);
    let server = Server::http(addr).map_err(|e| e.to_string())?;
    let auth = format!("Bearer {token}");
    let mut client = Client::new(true);
    for mut req in server.incoming_requests() {
        let header = |name: &'static str| {
            req.headers()
                .iter()
                .find(|h| h.field.equiv(name))
                .map(|h| h.value.as_str())
        };
        let status = if req.url() != "/mcp" {
            404
        } else if header("Origin").is_some() {
            403
        } else if header("Authorization") != Some(&auth) {
            401
        } else if req.method() != &Method::Post {
            405
        } else {
            200
        };
        if status != 200 {
            let _ = req.respond(Response::empty(status));
            continue;
        }
        let mut data = String::new();
        if req
            .as_reader()
            .take(1048577)
            .read_to_string(&mut data)
            .is_err()
            || data.len() > 1048576
        {
            let _ = req.respond(Response::empty(413));
            continue;
        }
        if let Some(v) = respond(&mut client, &data) {
            let _ = req.respond(
                Response::from_string(v.to_string())
                    .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
            );
        } else {
            let _ = req.respond(Response::empty(202));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rpc() {
        let mut c = Client::new(false);
        assert!(respond(
            &mut c,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        let r = respond(&mut c, r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#).unwrap();
        assert_eq!(r["id"], 7);
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 12);
        assert_eq!(respond(&mut c, "bad").unwrap()["error"]["code"], -32700);
    }
}
