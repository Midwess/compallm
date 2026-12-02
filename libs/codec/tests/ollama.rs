#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::ollama::request::{OllamaRequestDecoder, OllamaRequestEncoder};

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
