use serde_json::Value;

/// Compile live MCP `tools/list` definitions into a compact, high-signal system prompt
/// for Web AI chats (Gemini, AI Studio, ChatGPT, Claude).
///
/// Unlike naive compactors that strip optional fields or flatten `array<object>` into `object[]`,
/// this preserves required + key optional params AND 1-level nested item properties so batch
/// tools (such as `run_flow.steps`) work reliably on turn 1 without extra schema-lookup rounds.
pub fn compile_web_prompt(tools: &[Value]) -> String {
    let mut lines = Vec::with_capacity(tools.len() + 24);
    lines.push("[MCP Web Bridge — live local tools]".to_string());
    lines.push("<system>".to_string());
    lines.push("You have real local tools via MCP Web Bridge. Emit a ```jsonl block as plain text, then STOP and wait for <function_result>. Never fabricate tool outputs or write Python/tool_code.".to_string());
    lines.push(String::new());
    lines.push("FORMAT (one JSON object per line inside ```jsonl):".to_string());
    lines.push("```jsonl".to_string());
    lines.push(r#"{"type":"function_call_start","name":"TOOL_NAME","call_id":1}"#.to_string());
    lines.push(r#"{"type":"parameter","key":"PARAM_NAME","value":"JSON_OR_STRING"}"#.to_string());
    lines.push(r#"{"type":"function_call_end","call_id":1}"#.to_string());
    lines.push("```".to_string());
    lines.push(String::new());
    lines.push("EFFICIENCY RULES:".to_string());
    lines.push(
        "- Be concise: NO multi-paragraph essays or step-by-step commentary before calling a tool."
            .to_string(),
    );
    lines.push("- Batch deterministic sequences (2-20 steps) into a SINGLE batch call (e.g. `run_flow`) so focus never bounces back to the browser mid-menu or mid-dialog.".to_string());
    lines.push(
        "- Independent read-only calls may share one ```jsonl block (incrementing call_id from 1)."
            .to_string(),
    );
    lines.push("- Text-First perception: omit screenshots unless visual/canvas verification is required; avoid repeated `disable_diffing: true`; pass `include_related: true` to inspect modal child dialogs and `interactive_only: true` on dense UIs.".to_string());
    lines.push(
        "- Prefer semantic UIA selectors or keyboard shortcuts over blind pixel coordinates."
            .to_string(),
    );
    if tools.iter().any(|t| t["name"].as_str() == Some("skill")) {
        lines.push("- Dynamic atomic catalog: tools listed below are directly callable; ANY atomic tool name (e.g. pointer_control, window_input, click, type_text, window_state, accessibility_tree) can ALSO be called by exact name. Find names+schemas with skill(action=\"discover\", query=\"...\") or skill(action=\"recommend\", goal=\"...\"), or run via skill(action=\"invoke\", tool=\"<name>\", args={...}). Check \"_next_tools\" in tool results for context-ranked next-step suggestions.".to_string());
    }
    lines.push(String::new());
    lines.push(format!("TOOLS ({}):", tools.len()));

    for tool in tools {
        let name = tool["name"].as_str().unwrap_or("unknown");
        let desc = truncate_clean(tool["description"].as_str().unwrap_or(""), 120);
        let sig = format_schema(&tool["inputSchema"]);
        if desc.is_empty() {
            lines.push(format!("- {name}{sig}"));
        } else {
            lines.push(format!("- {name}{sig} — {desc}"));
        }
    }

    lines.push("</system>".to_string());
    lines.join("\n")
}

fn format_schema(schema: &Value) -> String {
    let Some(obj) = schema.as_object() else {
        return "()".to_string();
    };
    let props = obj.get("properties").and_then(|v| v.as_object());
    let req: Vec<&str> = obj
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();

    let Some(props_map) = props else {
        return "()".to_string();
    };

    let mut items = Vec::new();
    for key in &req {
        let ty = props_map.get(*key).map(format_type).unwrap_or_default();
        if ty.is_empty() {
            items.push((*key).to_string());
        } else {
            items.push(format!("{key}: {ty}"));
        }
    }

    let mut opt_keys: Vec<&String> = props_map
        .keys()
        .filter(|k| !req.contains(&k.as_str()))
        .collect();
    opt_keys.sort();

    let max_total = 12usize;
    let remaining = max_total.saturating_sub(items.len());
    for key in opt_keys.iter().take(remaining) {
        let ty = format_type(&props_map[*key]);
        if ty.is_empty() {
            items.push(format!("{key}?"));
        } else {
            items.push(format!("{key}?: {ty}"));
        }
    }
    if opt_keys.len() > remaining {
        items.push("…".to_string());
    }

    format!("({})", items.join(", "))
}

fn format_type(prop: &Value) -> String {
    let Some(obj) = prop.as_object() else {
        return String::new();
    };
    if let Some(en) = obj.get("enum").and_then(|v| v.as_array()) {
        let vals: Vec<&str> = en.iter().filter_map(|v| v.as_str()).collect();
        if !vals.is_empty() {
            if vals.len() <= 8 {
                return vals.join("|");
            }
            return format!("{}|…", vals[..8].join("|"));
        }
    }
    let ty = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match ty {
        "boolean" => "bool".to_string(),
        "integer" => "int".to_string(),
        "number" => "num".to_string(),
        "object" => format_object_keys(obj, "object"),
        "array" => {
            if let Some(items) = obj.get("items").and_then(|v| v.as_object()) {
                let it = items.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if it == "object" {
                    return format!("{}[]", format_object_keys(items, "object"));
                } else if it == "string" {
                    return "string[]".to_string();
                }
            }
            "array".to_string()
        }
        _ => String::new(),
    }
}

fn format_object_keys(obj: &serde_json::Map<String, Value>, fallback: &str) -> String {
    let req: Vec<String> = obj
        .get("required")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut keys = req.clone();
    if let Some(props) = obj.get("properties").and_then(|v| v.as_object()) {
        let mut extras: Vec<&String> = props.keys().filter(|k| !req.contains(*k)).collect();
        extras.sort();
        for k in extras {
            keys.push(k.clone());
        }
    }
    if keys.is_empty() {
        fallback.to_string()
    } else if keys.len() <= 10 {
        format!("{{{}}}", keys.join(", "))
    } else {
        format!("{{{}, …}}", keys[..10].join(", "))
    }
}

fn truncate_clean(s: &str, max_chars: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{out}…")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_nested_array_object_keys_and_optional_params() {
        let tools = vec![json!({
            "name": "run_flow",
            "description": "Execute multi-step sequence in one call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "window": { "type": "string" },
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "op": { "type": "string" },
                                "selector": { "type": "string" },
                                "text": { "type": "string" },
                                "combo": { "type": "string" }
                            },
                            "required": ["op"]
                        }
                    }
                },
                "required": ["steps"]
            }
        })];
        let prompt = compile_web_prompt(&tools);
        assert!(prompt.contains("run_flow(steps: {op, combo, selector, text}[], window?)"));
        assert!(prompt.contains("```jsonl"));
        assert!(prompt.contains("</system>"));
        assert!(!prompt.contains("Dynamic atomic catalog:"));
    }

    #[test]
    fn dynamic_catalog_hint_and_long_enum_preview_for_skill() {
        let tools = vec![json!({
            "name": "skill",
            "description": "Invoke any atomic tool",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["discover", "invoke", "recommend", "evolve", "list", "inspect", "compile", "run", "delete", "update"] }
                }
            }
        })];
        let prompt = compile_web_prompt(&tools);
        assert!(prompt.contains("Dynamic atomic catalog:"));
        assert!(prompt.contains("pointer_control"));
        assert!(prompt.contains("discover|invoke|recommend|evolve|list|inspect|compile|run|…"));
    }
}
