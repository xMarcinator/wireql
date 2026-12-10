//! The Language Server Protocol around the analysis functions: JSON-RPC
//! messages with `Content-Length` headers, one after another.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

use crate::{completions, definition, diagnostics, hover, offset_of, CompletionKind, Position};

/// Read one message. `None` at the end of the input.
fn read_message(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "message without Content-Length"))?;
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn write_message(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

fn position(value: &Value) -> Position {
    Position {
        line: value["line"].as_u64().unwrap_or(0) as u32,
        character: value["character"].as_u64().unwrap_or(0) as u32,
    }
}

fn position_json(p: Position) -> Value {
    json!({ "line": p.line, "character": p.character })
}

fn publish(output: &mut impl Write, uri: &str, text: &str) -> io::Result<()> {
    let list: Vec<Value> = diagnostics(text)
        .into_iter()
        .map(|d| {
            json!({
                "range": { "start": position_json(d.start), "end": position_json(d.end) },
                "severity": 1,
                "source": "wireql",
                "message": d.message,
            })
        })
        .collect();
    write_message(
        output,
        &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": uri, "diagnostics": list } }),
    )
}

/// Serve until the client sends `exit` or closes the input.
pub fn serve(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    let mut documents: HashMap<String, String> = HashMap::new();
    while let Some(message) = read_message(input)? {
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
        // The open document a request is about, and the cursor in it.
        let cursor = || documents.get(&uri).map(|text| (text.as_str(), offset_of(text, position(&params["position"]))));

        let result = match method {
            "initialize" => json!({
                "capabilities": {
                    // 1 = the client sends the whole text on every change.
                    "textDocumentSync": 1,
                    "completionProvider": { "triggerCharacters": [" ", "[", "("] },
                    "hoverProvider": true,
                    "definitionProvider": true,
                },
                "serverInfo": { "name": "wireql-lsp", "version": env!("CARGO_PKG_VERSION") },
            }),
            "shutdown" => Value::Null,
            "exit" => return Ok(()),
            "textDocument/didOpen" => {
                let text = params["textDocument"]["text"].as_str().unwrap_or("").to_string();
                publish(output, &uri, &text)?;
                documents.insert(uri, text);
                continue;
            }
            "textDocument/didChange" => {
                if let Some(text) = params["contentChanges"].as_array().and_then(|c| c.last()).and_then(|c| c["text"].as_str()) {
                    publish(output, &uri, text)?;
                    documents.insert(uri, text.to_string());
                }
                continue;
            }
            "textDocument/didClose" => {
                documents.remove(&uri);
                // Clear what was shown for the file.
                write_message(
                    output,
                    &json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": { "uri": uri, "diagnostics": [] } }),
                )?;
                continue;
            }
            "textDocument/completion" => match cursor() {
                Some((text, offset)) => completions(text, offset)
                    .into_iter()
                    .map(|c| {
                        // The protocol's CompletionItemKind numbers.
                        let kind = match c.kind {
                            CompletionKind::Keyword => 14,
                            CompletionKind::Scalar => 25, // TypeParameter: a built-in type
                            CompletionKind::Type => 22,   // Struct
                            CompletionKind::Id => 12,     // Value
                        };
                        json!({ "label": c.label, "kind": kind, "detail": c.detail })
                    })
                    .collect(),
                None => json!([]),
            },
            "textDocument/hover" => match cursor().and_then(|(text, offset)| hover(text, offset)) {
                Some(markdown) => json!({ "contents": { "kind": "markdown", "value": markdown } }),
                None => Value::Null,
            },
            "textDocument/definition" => match cursor().and_then(|(text, offset)| definition(text, offset)) {
                Some((start, end)) => json!({ "uri": uri, "range": { "start": position_json(start), "end": position_json(end) } }),
                None => Value::Null,
            },
            _ => {
                // An unknown request gets an error; an unknown notification is ignored.
                if message.get("id").is_some() {
                    write_message(
                        output,
                        &json!({ "jsonrpc": "2.0", "id": message["id"], "error": { "code": -32601, "message": format!("method not supported: {method}") } }),
                    )?;
                }
                continue;
            }
        };
        if message.get("id").is_some() {
            write_message(output, &json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }))?;
        }
    }
    Ok(())
}
