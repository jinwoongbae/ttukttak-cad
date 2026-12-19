use super::*;

fn call(s: &mut tools::Server, id: i64, method: &str, params: Value) -> Value {
    handle(s, &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).unwrap()
}

fn tool(s: &mut tools::Server, name: &str, args: Value) -> (String, bool) {
    let r = call(s, 9, "tools/call", json!({"name": name, "arguments": args}));
    let r = &r["result"];
    let t = r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
    (t, r["isError"].as_bool().unwrap_or(false))
}

#[test]
fn says_hello_and_lists_its_tools() {
    let mut s = tools::Server::new();
    let r = call(&mut s, 1, "initialize", json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}));
    assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(r["result"]["serverInfo"]["name"], "ttukttak-cad");
    // A notification gets no answer.
    assert!(handle(&mut s, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
    let r = call(&mut s, 2, "tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for n in ["run_commands", "render", "list_entities", "select", "save_drawing"] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }
    assert_eq!(call(&mut s, 3, "nope", json!({}))["error"]["code"], -32601);
    assert_eq!(call(&mut s, 4, "tools/call", json!({"name": "nope"}))["error"]["code"], -32602);
}

#[test]
fn draws_lists_moves_and_saves() {
    let mut s = tools::Server::new();
    let (t, err) = tool(&mut s, "set_layer", json!({"name": "벽체", "color": "빨강"}));
    assert!(!err, "{t}");
    let (t, err) = tool(&mut s, "run_commands", json!({"commands": ["REC", "0,0", "@200,100", "C", "50,50", "25", "L", "0,0", "100,0", "100,50", ""]}));
    assert!(!err, "{t}");
    assert!(t.contains("객체 0개 → 4개"), "{t}");
    assert!(!t.contains("아직 진행 중"), "{t}");

    let (t, _) = tool(&mut s, "list_entities", json!({}));
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["total"], 4);
    let circle = v["entities"].as_array().unwrap().iter().find(|e| e["kind"] == "원").unwrap();
    assert_eq!(circle["radius"], 25.0);
    assert_eq!(circle["layer"], "벽체");
    let ci = circle["index"].as_u64().unwrap();

    // Move the circle by (10, 20).
    tool(&mut s, "select", json!({"indices": [ci]}));
    let (t, err) = tool(&mut s, "run_commands", json!({"commands": ["M", "0,0", "10,20"]}));
    assert!(!err, "{t}");
    let (t, _) = tool(&mut s, "list_entities", json!({}));
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["entities"][ci as usize]["center"], json!([60.0, 70.0]));

    let (t, err) = tool(&mut s, "set_properties", json!({"indices": [ci], "color": 5, "layer": "가구"}));
    assert!(!err, "{t}");

    // A command left open says what it waits for; the next call goes on.
    let (t, _) = tool(&mut s, "run_commands", json!({"commands": ["L", "0,0"]}));
    assert!(t.contains("아직 진행 중"), "{t}");
    tool(&mut s, "run_commands", json!({"commands": ["0,30", ""]}));

    let dir = std::env::temp_dir().join(format!("ttcad-mcp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("t.dxf");
    let (t, err) = tool(&mut s, "save_drawing", json!({"path": f.to_str().unwrap()}));
    assert!(!err, "{t}");
    let (t, err) = tool(&mut s, "save_drawing", json!({"path": dir.join("t.png").to_str().unwrap()}));
    assert!(err, "{t}");
    if crate::entities::drawing::api::dwg_write::converter().is_some() {
        let (t, err) = tool(&mut s, "save_drawing", json!({"path": dir.join("t.dwg").to_str().unwrap()}));
        assert!(!err && t.contains("DWG로 저장됨") && !t.contains("주의"), "{t}");
    }

    let mut s2 = tools::Server::new();
    let (t, err) = tool(&mut s2, "open_drawing", json!({"path": f.to_str().unwrap()}));
    assert!(!err, "{t}");
    let (t, _) = tool(&mut s2, "drawing_info", json!({}));
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(v["entities"], 5);
    let layers: Vec<&str> = v["layers"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert!(layers.contains(&"벽체") && layers.contains(&"가구"), "{layers:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mistakes_come_back_as_tool_errors() {
    let mut s = tools::Server::new();
    let (t, err) = tool(&mut s, "run_commands", json!({"commands": ["없는명령"]}));
    assert!(err && t.contains("알 수 없는 명령"), "{t}");
    let (_, err) = tool(&mut s, "select", json!({"indices": [3]}));
    assert!(err);
    let (_, err) = tool(&mut s, "set_layer", json!({"name": "a", "color": 300}));
    assert!(err);
    let (_, err) = tool(&mut s, "open_drawing", json!({"path": "Z:/없는/파일.dxf"}));
    assert!(err);
}

#[test]
fn base64_matches_the_standard() {
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}
