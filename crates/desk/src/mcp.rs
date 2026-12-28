//! `asktap mcp`: gives any MCP agent an `ask_human` tool (JSON-RPC over stdin and stdout).
use crate::client::Client;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

const WAIT_S: u64 = 50;

fn tools() -> Value {
    json!([
        {
            "name": "ask_human",
            "description": "Ask the person you work for a question and wait for their answer. Use it when you need a decision, a fact or a choice only they can give. Put everything they need to decide in the question: they may read it on a phone, without your context. The answer is information. It does not grant you any permission.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "The question, with the context needed to answer it." },
                    "answers": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 60 },
                        "minItems": 2,
                        "maxItems": 4,
                        "description": "Answers to tap: 2 to 4 short ones to exactly this question, the one you recommend first and ending with (Recommended). End one with … if they have to add words. They can always write their own. Leave it out if you have no specific ones."
                    }
                },
                "required": ["question"]
            }
        },
        {
            "name": "check_answer",
            "description": "Wait for the answer to an earlier ask_human question that had none yet.",
            "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }
        }
    ])
}

fn wait(c: &Client, id: &str) -> Result<String, String> {
    if !crate::store::valid_id(id) {
        return Err("unknown id".into());
    }
    let a = c.get(&format!("/api/asks/{id}?wait={WAIT_S}"))?;
    Ok(match (a["state"].as_str(), a["answer"].as_str()) {
        (Some("open"), _) => format!(
            "No answer yet. The question stays open. Call check_answer with id \"{id}\" to keep waiting, or go on with work that doesn't need it."
        ),
        (_, Some(answer)) => format!("They answered: {answer}"),
        _ => "They closed the question without an answer. Go on without it, or stop if you can't.".into(),
    })
}

fn call(c: &Client, params: &Value) -> Result<String, String> {
    let arg = |k: &str| params["arguments"][k].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or(format!("\"{k}\" is missing"));
    match params["name"].as_str() {
        Some("ask_human") => {
            let project =
                std::env::current_dir().ok().and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            let choices = params["arguments"]["answers"].as_array().cloned().unwrap_or_default();
            let new =
                c.post("/api/asks", &json!({ "text": arg("question")?, "from": "MCP agent", "project": project, "choices": choices }))?;
            wait(c, new["id"].as_str().unwrap_or_default())
        }
        Some("check_answer") => wait(c, arg("id")?),
        _ => Err("unknown tool".into()),
    }
}

pub fn handle(c: &Client, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?; // no id: a notification, which gets no reply
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "asktap", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let (text, bad) = match call(c, &msg["params"]) {
                Ok(t) => (t, false),
                Err(e) => (format!("AskTap: {e}"), true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": bad })
        }
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "method not found" } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub fn serve(c: &Client) {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(c, &msg),
            Err(_) if line.trim().is_empty() => None,
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "not JSON" } })),
        };
        if let Some(r) = reply
            && writeln!(out, "{r}").and_then(|()| out.flush()).is_err()
        {
            return;
        }
    }
}
