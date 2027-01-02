#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::ollama::request::{OllamaRequestDecoder, OllamaRequestEncoder};

#[path = "support/response.rs"]
mod response;

#[test]
fn json_response_round_trip() {
    use codec::llm::text::protocol::ollama::response::text::{
        OllamaTextResponseDecoder, OllamaTextResponseEncoder,
    };

    let body = br#"{"model":"qwen3","message":{"role":"assistant","content":"Caf\u00e9 weather report","thinking":"Check the forecast.","tool_calls":[{"id":"weather_1","function":{"name":"weather","arguments":{"city":"Boston"}}},{"function":{"name":"weather","arguments":{"city":"Seattle"}}}]},"done":true,"done_reason":"length","prompt_eval_count":12,"eval_count":4,"total_duration":100,"load_duration":10,"prompt_eval_duration":30,"eval_duration":60}"#;
    let error = br#"{"error":"model not found"}"#;
    response::json_roundtrip::<OllamaTextResponseDecoder, OllamaTextResponseEncoder>(body, error);
}

#[test]
fn ndjson_response_round_trip() {
    use codec::llm::text::protocol::ollama::response::ndjson::{
        OllamaNdjsonResponseDecoder, OllamaNdjsonResponseEncoder,
    };

    let prefix = concat!(
        r#"{"model":"qwen3","message":{"role":"assistant","content":"","thinking":"Check the forecast."},"done":false}"#,
        "\r\n",
        r#"{"model":"qwen3","message":{"role":"assistant","content":"Caf\u00e9"},"done":false}"#,
        "\n",
    );
    let terminal = "{\"model\":\"qwen3\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\",\"prompt_eval_count\":3,\"eval_count\":2}\n";
    response::sse_roundtrip::<OllamaNdjsonResponseDecoder, OllamaNdjsonResponseEncoder>(
        prefix,
        terminal,
        "{\"error\":\"model not found\"}\n",
        500,
    );

    let missing_separator = format!("{}{terminal}", prefix.trim_end());
    assert!(
        response::events::<OllamaNdjsonResponseDecoder>(missing_separator.as_bytes(), 1).is_err()
    );
    let trailing = format!("{prefix}{terminal}{prefix}");
    assert!(response::events::<OllamaNdjsonResponseDecoder>(trailing.as_bytes(), 17).is_err());

    use codec::encoder::Encoder;
    use codec::llm::text::component::SSETextResponseComponent;
    use codec::llm::text::protocol::copenai::response::sse::{
        CompatibleOpenAISseResponseDecoder, CompatibleOpenAISseResponseEncoder,
    };

    let source = format!("{prefix}{terminal}");
    let mut encoder = CompatibleOpenAISseResponseEncoder::new();
    let mut wire = Vec::new();
    response::decode(
        OllamaNdjsonResponseDecoder::new(),
        source.as_bytes(),
        7,
        |mut component| {
            if let SSETextResponseComponent::Delta { metadata, .. } = &mut component {
                metadata.id = "chat_1";
                metadata.created = Some(1);
            }
            response::write_component(&mut encoder, Some(&mut component), 11, &mut wire);
        },
    )
    .unwrap();
    response::write_component::<SSETextResponseComponent<&str>>(&mut encoder, None, 11, &mut wire);
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
    let events = response::events::<CompatibleOpenAISseResponseDecoder>(&wire, 7).unwrap();
    let terminal = events.last().unwrap();
    assert_eq!(terminal.usage().unwrap().total_tokens, 5);
    assert!(
        matches!(terminal.choices(), Some(codec::llm::text::component::Collection::Single(choice)) if choice.finish_reason.as_deref() == Some("stop"))
    );
}

#[test]
fn ndjson_tool_calls_and_timings_round_trip() {
    use codec::llm::text::component::{Collection, ResponseTiming};
    use codec::llm::text::protocol::ollama::response::ndjson::{
        OllamaNdjsonResponseDecoder, OllamaNdjsonResponseEncoder,
    };

    let prefix = concat!(
        r#"{"model":"qwen3","message":{"role":"assistant","content":"","tool_calls":[{"id":"weather_1","function":{"index":0,"name":"weather","arguments":{"city":"Boston"}}},{"function":{"name":"weather","arguments":{"city":"Seattle"}}}]},"done":false}"#,
        "\n",
    );
    let terminal = concat!(
        r#"{"model":"qwen3","done":true,"done_reason":"stop","prompt_eval_count":3,"eval_count":2,"total_duration":100,"load_duration":10,"prompt_eval_duration":30,"eval_duration":60}"#,
        "\n",
    );
    response::sse_roundtrip::<OllamaNdjsonResponseDecoder, OllamaNdjsonResponseEncoder>(
        prefix,
        terminal,
        "{\"error\":\"model not found\"}\n",
        500,
    );

    let source = format!("{prefix}{terminal}");
    let events = response::events::<OllamaNdjsonResponseDecoder>(source.as_bytes(), 1).unwrap();
    let [calls, terminal] = events.as_slice() else {
        panic!("expected a tool record and a terminal record");
    };
    let Some(Collection::Single(choice)) = calls.choices() else {
        panic!("missing choice");
    };
    let Some(Collection::Owned(calls)) = &choice.output.tool_calls else {
        panic!("missing tool calls");
    };
    assert_eq!(calls[0].id.as_deref(), Some("weather_1"));
    assert_eq!(calls[1].index, 1);
    assert_eq!(calls[1].arguments.as_deref(), Some(r#"{"city":"Seattle"}"#));
    let Some(Collection::Single(choice)) = terminal.choices() else {
        panic!("missing terminal choice");
    };
    assert_eq!(choice.finish_reason.as_deref(), Some("tool_calls"));
    assert_eq!(choice.native_finish_reason.as_deref(), Some("stop"));
    assert_eq!(
        *terminal.usage().unwrap().timing.as_deref().unwrap(),
        ResponseTiming {
            total_duration: Some(100),
            load_duration: Some(10),
            prompt_eval_duration: Some(30),
            eval_duration: Some(60),
        }
    );
}

#[test]
fn chat_text_parts_flatten_without_separators() {
    use codec::llm::text::protocol::copenai::request::CompatibleOpenAIRequestDecoder;

    let body = br#"{"model":"gemma3","stream":false,"messages":[{"role":"user","content":[{"type":"text","text":"caf\u00e9"},{"type":"text","text":" noir"},{"type":"text","text":"!"}]}]}"#;
    let expected = serde_json::json!({
        "model": "gemma3",
        "stream": false,
        "messages": [{"role": "user", "content": "caf\u{e9} noir!"}]
    });
    request_profile::round_trip_with_expected(
        "compatible OpenAI to Ollama text parts",
        body,
        CompatibleOpenAIRequestDecoder::new(JsonDecoder::new()),
        OllamaRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
        &expected,
    );
}

#[test]
fn weather_request_round_trip() {
    let body = br#"{
  "model": "llama3.2",
  "messages": [
    {
      "role": "system",
      "content": "You are a helpful assistant."
    },
    {
      "role": "user",
      "content": "Can you check the weather and analyze the reasoning?"
    },
    {
      "role": "assistant",
      "content": "Let me check the weather for you."
    }
  ],
  "stream": true
}"#;
    request_profile::round_trip(
        "ollama",
        body,
        OllamaRequestDecoder::new(JsonDecoder::new()),
        OllamaRequestEncoder::new(JsonEncoder::new(), Default::default()),
        5,
    );
}

#[test]
fn tool_history_and_options_round_trip() {
    let body = br#"{"model":"qwen3","messages":[
        {"role":"user","content":"Check today and tomorrow."},
        {"role":"assistant","thinking":"Check each day.","tool_calls":[
            {"type":"function","function":{"index":0,"name":"weather","arguments":{"day":"today"}}},
            {"type":"function","function":{"index":1,"name":"weather","arguments":{"day":"tomorrow"}}}
        ]},
        {"role":"tool","tool_name":"weather","content":"Sunny"},
        {"role":"tool","tool_name":"weather","content":"Rain"}
    ],"tools":[{"type":"function","function":{"name":"weather","parameters":{"type":"object"}}}],
    "think":true,"format":{"type":"object"},"stream":false,
    "options":{"num_predict":1500,"top_p":1.0,"top_k":50,"stop":["User:"]}}"#;
    request_profile::round_trip(
        "ollama tool history and options",
        body,
        OllamaRequestDecoder::new(JsonDecoder::new()),
        OllamaRequestEncoder::new(JsonEncoder::new(), Default::default()),
        13,
    );
    request_profile::assert_fragmented_matches(body, || {
        OllamaRequestDecoder::new(JsonDecoder::new())
    });

    use codec::decoder::{Decoder, DecoderStatus};
    use codec::llm::text::component::{Role, TextRequestComponent};
    let mut input = body.as_slice();
    let mut decoder = OllamaRequestDecoder::new(JsonDecoder::new());
    let mut results = Vec::new();
    loop {
        match decoder.next(&mut input, true).unwrap() {
            DecoderStatus::Component(TextRequestComponent::Message(message))
                if message.role == Role::Tool =>
            {
                results.push(message.tool_call_id.unwrap().to_owned());
            }
            DecoderStatus::Component(_) => {}
            DecoderStatus::Finished => break,
            DecoderStatus::NeedInput => panic!("fixture was provided in full"),
        }
    }
    decoder.finish().unwrap();
    assert_eq!(results, ["ollama_call_0", "ollama_call_1"]);
}
