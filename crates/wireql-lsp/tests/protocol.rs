//! Drives the server the way an editor does: framed JSON-RPC in, framed JSON-RPC out.

use serde_json::{json, Value};

fn frame(message: Value) -> String {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

fn run(messages: Vec<Value>) -> Vec<Value> {
    let input: String = messages.into_iter().map(frame).collect();
    let mut output = Vec::new();
    wireql_lsp::serve(&mut input.as_bytes(), &mut output).unwrap();
    let mut rest = std::str::from_utf8(&output).unwrap();
    let mut replies = Vec::new();
    while let Some(header_end) = rest.find("\r\n\r\n") {
        let length: usize = rest[..header_end].strip_prefix("Content-Length: ").unwrap().parse().unwrap();
        let body = &rest[header_end + 4..header_end + 4 + length];
        replies.push(serde_json::from_str(body).unwrap());
        rest = &rest[header_end + 4 + length..];
    }
    assert!(rest.is_empty());
    replies
}

const URI: &str = "file:///schema.wql";

fn open(text: &str) -> Value {
    json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": { "uri": URI, "text": text } } })
}

fn request(id: u32, method: &str, line: u32, character: u32) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method,
            "params": { "textDocument": { "uri": URI }, "position": { "line": line, "character": character } } })
}

#[test]
fn a_session_from_initialize_to_exit() {
    let replies = run(vec![
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        open("struct A { 1: x Nope }"),
        json!({ "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": { "textDocument": { "uri": URI }, "contentChanges": [{ "text": "struct A { 1: x u32 }\nstruct B { 1: a A  2: b  }" }] } }),
        request(2, "textDocument/completion", 1, 24),
        request(3, "textDocument/hover", 1, 16),
        request(4, "textDocument/definition", 1, 16),
        request(5, "textDocument/hover", 0, 2),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "workspace/symbol", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "textDocument/didClose", "params": { "textDocument": { "uri": URI } } }),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "shutdown" }),
        json!({ "jsonrpc": "2.0", "method": "exit" }),
        // Never read: the server has stopped.
        json!({ "jsonrpc": "2.0", "id": 8, "method": "shutdown" }),
    ]);
    assert_eq!(replies.len(), 10);

    let capabilities = &replies[0]["result"]["capabilities"];
    assert_eq!(capabilities["textDocumentSync"], 1);
    assert_eq!(capabilities["hoverProvider"], true);

    // Opened with an error.
    let shown = &replies[1]["params"];
    assert_eq!(replies[1]["method"], "textDocument/publishDiagnostics");
    assert_eq!(shown["uri"], URI);
    assert_eq!(shown["diagnostics"][0]["message"], "unknown type `Nope`");
    assert_eq!(shown["diagnostics"][0]["range"], json!({ "start": { "line": 0, "character": 16 }, "end": { "line": 0, "character": 20 } }));

    // Changed: that error is gone, the half-typed field is the new one.
    assert_eq!(replies[2]["params"]["diagnostics"].as_array().unwrap().len(), 1);
    assert_ne!(replies[2]["params"]["diagnostics"][0]["message"], "unknown type `Nope`");

    // Completion after `2: b ` offers types, found although the file does not parse.
    let labels: Vec<&str> = replies[3]["result"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap()).collect();
    assert!(labels.contains(&"u32") && labels.contains(&"A") && labels.contains(&"B"));

    assert_eq!(replies[4]["result"]["contents"]["value"], "```wql\nstruct A { 1: x u32 }\n```");
    assert_eq!(replies[5]["result"], json!({ "uri": URI, "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 8 } } }));
    assert_eq!(replies[6]["result"], Value::Null);
    assert_eq!(replies[7]["error"]["code"], -32601);
    // Closing clears the diagnostics.
    assert_eq!(replies[8]["params"]["diagnostics"], json!([]));
    assert_eq!(replies[9], json!({ "jsonrpc": "2.0", "id": 7, "result": null }));
}

#[test]
fn requests_about_unopened_files_get_empty_answers() {
    let replies = run(vec![request(1, "textDocument/completion", 0, 0), request(2, "textDocument/hover", 0, 0)]);
    assert_eq!(replies[0]["result"], json!([]));
    assert_eq!(replies[1]["result"], Value::Null);
}
