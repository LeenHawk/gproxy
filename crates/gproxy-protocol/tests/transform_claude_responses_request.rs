use gproxy_protocol::{
    Dialect,
    transform::{generate::claude_responses::*, identity::*},
    wire::{
        claude::{content as cc, generate_content as c},
        openai::responses as r,
    },
};
use serde_json::json;
fn flow() -> IdentityFlow {
    IdentityFlow::new(IdNamespace::with_bytes([88; 16]))
}
fn policy() -> TargetIdPolicy {
    TargetIdPolicy::new(Dialect::OpenAi)
}
#[test]
fn tools_controls_multiple_system_messages_and_multimodal_results_map_directly() {
    let input:c::GenerateContentRequestBody=serde_json::from_value(json!({"model":"claude","max_tokens":32,"system":"first","messages":[{"role":"system","content":"second"},{"role":"assistant","content":[{"type":"tool_use","id":"call","name":"f","input":{"x":1}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"call","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AQI="}},{"type":"text","text":"done"}]}]}],"tools":[{"name":"f","input_schema":{"type":"object","properties":{"x":{"type":"integer"}},"additionalProperties":false}}],"tool_choice":{"type":"tool","name":"f","disable_parallel_tool_use":true},"output_config":{"effort":"high","format":{"type":"json_schema","schema":{"type":"object"}}}})).unwrap();
    let output = claude_to_responses_request(input, "target", &mut flow(), &policy())
        .unwrap()
        .value;
    let wire = serde_json::to_value(&output).unwrap();
    assert!(wire.get("instructions").is_none());
    assert_eq!(wire["input"][0]["role"], "developer");
    assert_eq!(wire["input"][0]["content"], "first");
    assert_eq!(wire["input"][1]["content"], "second");
    assert_eq!(wire["parallel_tool_calls"], false);
    assert_eq!(
        wire["tools"][0]["parameters"]["additionalProperties"],
        false
    );
    assert_eq!(wire["input"][3]["output"][0]["type"], "input_image");
    assert_eq!(wire["reasoning"]["effort"], "high");
    let back = responses_to_claude_request(output, "claude", ClaudeRequestContext::default())
        .unwrap()
        .value;
    let gproxy_protocol::claude::count_tokens::SystemPrompt::Blocks(blocks) = back.system.unwrap()
    else {
        panic!()
    };
    assert_eq!(blocks.len(), 2);
}

#[test]
fn raw_input_and_file_urls_keep_native_fields() {
    let input: r::GenerateContentRequestBody = serde_json::from_value(
        json!({"model":"source","max_output_tokens":8,"input":"hello","instructions":"rules"}),
    )
    .unwrap();
    let output = responses_to_claude_request(input, "target", ClaudeRequestContext::default())
        .unwrap()
        .value;
    assert_eq!(output.messages.len(), 1);
    assert_eq!(output.model, "target");
    let input:c::GenerateContentRequestBody=serde_json::from_value(json!({"model":"claude","max_tokens":8,"messages":[{"role":"user","content":[{"type":"document","source":{"type":"url","url":"https://example/doc.pdf"}}]}]})).unwrap();
    let output = claude_to_responses_request(input, "target", &mut flow(), &policy())
        .unwrap()
        .value;
    assert_eq!(
        serde_json::to_value(output).unwrap()["input"][0]["content"][0]["file_url"],
        "https://example/doc.pdf"
    );
}
#[test]
fn claude_carried_reasoning_restores_thinking_and_anything_else_is_dropped() {
    // The client carries the Claude signature in encrypted_content behind
    // `claude:`; a later request rebuilds the block from the item alone.
    let reasoning = |encrypted: serde_json::Value| {
        let mut item = json!({"type":"reasoning","id":"rs_any","summary":[],"content":[{"type":"reasoning_text","text":"native text"}]});
        if !encrypted.is_null() {
            item["encrypted_content"] = encrypted;
        }
        let request: r::GenerateContentRequestBody = serde_json::from_value(json!({
            "model":"claude","max_output_tokens":8,
            "input":[item,{"type":"message","role":"user","content":"next"}]
        }))
        .unwrap();
        let back = responses_to_claude_request(request, "claude", ClaudeRequestContext::default())
            .unwrap()
            .value;
        serde_json::to_value(back.messages).unwrap()
    };
    assert_eq!(
        reasoning(json!("claude:native-signature"))[0]["content"],
        json!([{"type":"thinking","thinking":"native text","signature":"native-signature"}])
    );
    for foreign in [
        json!(null),
        json!("gAAAAopenai-ciphertext"),
        json!("gemini:gemini-signature"),
        json!("claude:"),
    ] {
        let messages = reasoning(foreign.clone());
        assert_eq!(
            messages.as_array().unwrap().len(),
            1,
            "{foreign}: {messages}"
        );
        assert_eq!(messages[0]["role"], "user", "{foreign}");
    }
}
#[test]
fn identity_transaction_rolls_back_on_late_unrepresentable_block() {
    let input:c::GenerateContentRequestBody=serde_json::from_value(json!({"model":"claude","max_tokens":8,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"call","name":"f","input":{}},{"type":"redacted_thinking","data":"opaque"}]}]})).unwrap();
    let mut ids = flow();
    assert!(claude_to_responses_request(input, "target", &mut ids, &policy()).is_err());
    assert!(
        ids.lookup_source(
            &SourceIdentity::new(Dialect::Claude, Some("call".into()), 0),
            IdentityRole::ToolCall
        )
        .is_none()
    );
}

#[test]
fn mcp_connector_and_paired_history_preserve_native_no_approval_contract() {
    let input:c::GenerateContentRequestBody=serde_json::from_value(json!({"model":"claude","max_tokens":8,"mcp_servers":[{"type":"url","name":"server","url":"https://example/mcp","authorization_token":"test-token","tool_configuration":{"enabled":true,"allowed_tools":["f"]}}],"messages":[{"role":"assistant","content":[{"type":"mcp_tool_use","id":"mcp-id","input":{"x":1},"name":"f","server_name":"server"},{"type":"mcp_tool_result","tool_use_id":"mcp-id","is_error":false,"content":"result"}]}]})).unwrap();
    let output = claude_to_responses_request(input, "target", &mut flow(), &policy())
        .unwrap()
        .value;
    let wire = serde_json::to_value(&output).unwrap();
    assert_eq!(wire["tools"][0]["require_approval"], "never");
    assert_eq!(wire["tools"][0]["authorization"], "test-token");
    assert_eq!(wire["input"][0]["type"], "mcp_call");
    assert_eq!(wire["input"][0]["output"], "result");
    let back = responses_to_claude_request(output, "claude", ClaudeRequestContext::default())
        .unwrap()
        .value;
    assert_eq!(back.mcp_servers.unwrap()[0].url, "https://example/mcp");
    let cc::MessageContent::Blocks(blocks) = &back.messages[0].content else {
        panic!()
    };
    assert_eq!(blocks.len(), 2);
    let mut requires_approval = wire;
    requires_approval["tools"][0]["require_approval"] = json!("always");
    assert!(
        responses_to_claude_request(
            serde_json::from_value(requires_approval).unwrap(),
            "claude",
            ClaudeRequestContext::default()
        )
        .is_ok()
    );
}

#[test]
fn image_file_data_becomes_a_claude_image_in_messages_and_tool_results() {
    let png = "iVBORw0KGgo=";
    let data = format!("data:image/png;base64,{png}");
    let input: r::GenerateContentRequestBody = serde_json::from_value(json!({
        "model":"gpt", "max_output_tokens":32,
        "input":[
            {"type":"message","role":"user","content":[
                {"type":"input_text","text":"look"},
                {"type":"input_file","file_data":data,"filename":"a.png"}
            ]},
            {"type":"function_call","call_id":"call","name":"f","arguments":"{}"},
            {"type":"function_call_output","call_id":"call","output":[
                {"type":"input_file","file_data":data,"filename":"b.png"}
            ]}
        ]
    }))
    .unwrap();
    let output = responses_to_claude_request(input, "claude", ClaudeRequestContext::default())
        .unwrap()
        .value;
    let wire = serde_json::to_value(&output).unwrap();
    let image =
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":png}});
    assert_eq!(wire["messages"][0]["content"][1], image, "{wire}");
    let result = wire["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .find(|block| block["type"] == "tool_result")
        .unwrap();
    assert_eq!(result["content"][0], image, "{wire}");
}

#[test]
fn request_cache_lifetime_is_inherited_unless_a_breakpoint_overrides_it() {
    for (ttl, expected) in [("30m", "5m"), ("12h", "1h")] {
        let request: r::GenerateContentRequestBody = serde_json::from_value(json!({
            "max_output_tokens": 32,
            "prompt_cache_options": {"ttl": ttl},
            "input": [{"role":"user", "content":[
                {"type":"input_text","text":"shared","prompt_cache_breakpoint":{"mode":"explicit"}},
                {"type":"input_text","text":"short","prompt_cache_breakpoint":{"mode":"explicit","ttl":"30m"}},
                {"type":"input_text","text":"question"}
            ]}]
        })).unwrap();
        let converted =
            responses_to_claude_request(request.clone(), "claude", ClaudeRequestContext::default())
                .unwrap();
        let wire = serde_json::to_value(converted.value).unwrap();
        assert_eq!(wire["cache_control"]["ttl"], expected);
        assert_eq!(
            wire["messages"][0]["content"][0]["cache_control"]["ttl"],
            expected
        );
        assert_eq!(
            wire["messages"][0]["content"][1]["cache_control"]["ttl"],
            "5m"
        );
        assert!(
            wire["messages"][0]["content"][2]
                .get("cache_control")
                .is_none()
        );
        if ttl == "12h" {
            let error =
                gproxy_protocol::transform::generate::chat_responses::responses_to_chat_request(
                    request, "chat",
                )
                .unwrap_err();
            assert_eq!(
                error.kind(),
                gproxy_protocol::transform::TransformErrorKind::Unsupported
            );
        }
    }
}

#[test]
fn tools_a_client_search_loaded_are_declared_and_the_rest_wait_for_tool_search() {
    // As Claude Code sends it: its own search tool, deferred tools, and a
    // search result that loaded one of them by reference.
    let input: c::GenerateContentRequestBody = serde_json::from_value(json!({
        "model":"claude","max_tokens":32,
        "tools":[
            {"name":"ToolSearch","input_schema":{"type":"object","properties":{"query":{"type":"string"}}}},
            {"name":"mcp_fetch","input_schema":{"type":"object"},"defer_loading":true},
            {"name":"mcp_later","input_schema":{"type":"object"},"defer_loading":true}
        ],
        "messages":[
            {"role":"user","content":"fetch it"},
            {"role":"assistant","content":[{"type":"tool_use","id":"call","name":"ToolSearch","input":{"query":"fetch"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"call","content":[{"type":"tool_reference","tool_name":"mcp_fetch"}]}]}
        ]
    }))
    .unwrap();
    let wire = serde_json::to_value(
        claude_to_responses_request(input, "target", &mut flow(), &policy())
            .unwrap()
            .value,
    )
    .unwrap();
    let tools = wire["tools"].as_array().unwrap();
    let named = |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap();
    assert!(named("mcp_fetch").get("defer_loading").is_none());
    assert_eq!(named("mcp_later")["defer_loading"], true);
    assert_eq!(
        tools
            .iter()
            .filter(|tool| tool["type"] == "tool_search")
            .count(),
        1
    );
    let output = wire["input"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .unwrap();
    assert_eq!(output["output"][0]["text"], "Tool loaded: mcp_fetch");
}

#[test]
fn a_claude_server_tool_search_and_what_it_found_become_responses_tool_search_items() {
    let input: c::GenerateContentRequestBody = serde_json::from_value(json!({
        "model":"claude","max_tokens":32,
        "tools":[
            {"type":"tool_search_tool_regex_20251119","name":"tool_search_tool_regex"},
            {"name":"weather","description":"Weather now","input_schema":{"type":"object"},"defer_loading":true}
        ],
        "messages":[
            {"role":"user","content":"weather?"},
            {"role":"assistant","content":[
                {"type":"server_tool_use","id":"srvtoolu_1","name":"tool_search_tool_regex","input":{"pattern":"weather"}},
                {"type":"tool_search_tool_result","tool_use_id":"srvtoolu_1","content":{
                    "type":"tool_search_tool_search_result",
                    "tool_references":[{"type":"tool_reference","tool_name":"weather"}]
                }}
            ]}
        ]
    }))
    .unwrap();
    let wire = serde_json::to_value(
        claude_to_responses_request(input, "target", &mut flow(), &policy())
            .unwrap()
            .value,
    )
    .unwrap();
    let tools = wire["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .filter(|tool| tool["type"] == "tool_search")
            .count(),
        1
    );
    let items = wire["input"].as_array().unwrap();
    let call = items
        .iter()
        .find(|item| item["type"] == "tool_search_call")
        .unwrap();
    let found = items
        .iter()
        .find(|item| item["type"] == "tool_search_output")
        .unwrap();
    assert_eq!(call["arguments"], json!({"pattern":"weather"}));
    assert_eq!(call["execution"], "server");
    assert_eq!(found["call_id"], call["call_id"]);
    assert_eq!(found["tools"][0]["name"], "weather");
    assert_eq!(found["tools"][0]["description"], "Weather now");
}

#[test]
fn a_responses_server_tool_search_reaches_claude_as_its_own_with_deferred_tools_kept() {
    let input: r::GenerateContentRequestBody = serde_json::from_value(json!({
        "model":"source","max_output_tokens":32,
        "tools":[
            {"type":"tool_search"},
            {"type":"function","name":"weather","parameters":{"type":"object"},"strict":null,"defer_loading":true}
        ],
        "input":[
            {"type":"message","role":"user","content":"weather?"},
            {"type":"tool_search_call","call_id":"call-s","arguments":{"query":"weather"},"execution":"server","status":"completed"},
            {"type":"tool_search_output","call_id":"call-s","execution":"server","status":"completed",
             "tools":[{"type":"function","name":"weather","parameters":{"type":"object"},"strict":null}]}
        ]
    }))
    .unwrap();
    let wire = serde_json::to_value(
        responses_to_claude_request(input, "claude", ClaudeRequestContext::default())
            .unwrap()
            .value,
    )
    .unwrap();
    let tools = wire["tools"].as_array().unwrap();
    assert!(
        tools
            .iter()
            .any(|tool| tool["type"] == "tool_search_tool_bm25_20251119")
    );
    let weather = tools.iter().find(|tool| tool["name"] == "weather").unwrap();
    assert_eq!(weather["defer_loading"], true);
    let blocks: Vec<_> = wire["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "assistant")
        .flat_map(|message| message["content"].as_array().unwrap().clone())
        .collect();
    assert_eq!(blocks[0]["type"], "server_tool_use");
    assert_eq!(blocks[0]["name"], "tool_search_tool_bm25");
    assert_eq!(blocks[0]["input"], json!({"query":"weather"}));
    assert_eq!(blocks[1]["type"], "tool_search_tool_result");
    assert_eq!(blocks[1]["tool_use_id"], blocks[0]["id"]);
    assert_eq!(
        blocks[1]["content"]["tool_references"][0]["tool_name"],
        "weather"
    );
}
