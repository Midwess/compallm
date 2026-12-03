#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::gemini::request::{GeminiRequestDecoder, GeminiRequestEncoder};

#[test]
fn request_round_trip() {
    let body = br#"{
  "systemInstruction": {
    "parts": [
      {
        "text": "You are a helpful assistant."
      }
    ]
  },
  "contents": [
    {
      "role": "user",
      "parts": [
        {
          "text": "Can you check the weather and analyze the reasoning?"
        }
      ]
    },
    {
      "role": "model",
      "parts": [
        {
          "text": "Let me check the weather for you."
        }
      ]
    }
  ]
}"#;
    request_profile::round_trip(
        "gemini",
        body,
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini-3-flash-preview"),
        GeminiRequestEncoder::new(JsonEncoder::new(), Default::default()),
        4,
    );
}

#[test]
fn request_encoder_writes_leading_instruction_and_configured_effort() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::llm::text::component::{
        Content, Message, ReasoningEffort, Role, TextRequestComponent,
    };
    use codec::llm::text::protocol::gemini::request::GeminiRequestEncoderConfiguration;

    let message = |role, text| {
        TextRequestComponent::Message(Message {
            role,
            content: Some(Content::Text(text)),
            tool_calls: None,
            tool_call_id: None,
            reasoning: None,
            reasoning_content: None,
            reasoning_details: None,
        })
    };
    let mut encoder = GeminiRequestEncoder::new(
        JsonEncoder::new(),
        GeminiRequestEncoderConfiguration {
            model: None,
            reasoning_effort: Some(ReasoningEffort::Low),
        },
    );
    let mut output = [0; 16 * 1024];
    let mut cursor = 0;
    #[cfg(feature = "copy-profile")]
    codec::json::copy_profile::take_staged_output_bytes();
    let measurement = request_profile::AllocationMeasurement::start();
    for mut component in [
        TextRequestComponent::Model("gemini-3-flash-preview"),
        message(Role::System, "Answer briefly."),
        message(Role::User, "Say hello."),
        message(Role::System, "Do not send this."),
        message(Role::Assistant, "Hello!"),
    ] {
        let EncoderStatus::ComponentFinished { written } = encoder
            .next(Some(&mut component), &mut output[cursor..])
            .unwrap()
        else {
            panic!("request exceeded the output buffer");
        };
        cursor += written;
    }
    let EncoderStatus::Finished { written } =
        <_ as Encoder<TextRequestComponent<&str>>>::next(&mut encoder, None, &mut output[cursor..])
            .unwrap()
    else {
        panic!("request exceeded the output buffer at finalization");
    };
    encoder.finish().unwrap();
    let encoded_len = cursor + written;
    let count = measurement.snapshot();
    drop(measurement);
    println!(
        "gemini request encoder (16 KiB output): {} allocations, {} reallocations, {} bytes requested",
        count.allocations, count.reallocations, count.requested_bytes,
    );
    #[cfg(feature = "copy-profile")]
    {
        let staged = codec::json::copy_profile::take_staged_output_bytes();
        println!(
            "gemini request encoder: {staged}/{encoded_len} output bytes staged ({:.2}%)",
            100.0 * staged as f64 / encoded_len as f64,
        );
        assert_eq!(staged, 0);
    }
    assert_eq!((count.allocations, count.reallocations), (0, 0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output[..encoded_len]).unwrap(),
        serde_json::json!({
            "systemInstruction": {"parts": [{"text": "Answer briefly."}]},
            "contents": [
                {"role": "user", "parts": [{"text": "Say hello."}]},
                {"role": "model", "parts": [{"text": "Hello!"}]}
            ],
            "generationConfig": {"thinkingConfig": {"thinkingLevel": "LOW"}}
        }),
    );
}

#[test]
fn fragmented_system_instruction() {
    use codec::decoder::{Decoder, DecoderStatus};
    use codec::llm::text::component::{Content, Role, TextRequestComponent};

    let mut decoder = GeminiRequestDecoder::new(JsonDecoder::new(), "model");
    let body = br#"{"systemInstruction":{"parts":[{"text":"Answer briefly."}]},"contents":[{"parts":[{"text":"Hello"}]}]}"#;
    let mut saw_instruction = false;
    for (i, byte) in body.iter().enumerate() {
        let mut input = std::slice::from_ref(byte);
        loop {
            match decoder.next(&mut input, i + 1 == body.len()).unwrap() {
                DecoderStatus::Component(TextRequestComponent::Message(message))
                    if message.role == Role::System =>
                {
                    assert_eq!(message.content, Some(Content::Text("Answer briefly.")));
                    saw_instruction = true;
                }
                DecoderStatus::Component(_) => {}
                DecoderStatus::NeedInput | DecoderStatus::Finished => break,
            }
        }
        assert!(input.is_empty());
    }
    decoder.finish().unwrap();
    assert!(saw_instruction);
}

#[path = "support/response.rs"]
mod response;

#[test]
fn json_response_round_trip() {
    use codec::llm::text::protocol::gemini::response::text::{
        GeminiTextResponseDecoder, GeminiTextResponseEncoder,
    };

    let body = br#"{"responseId":"resp_1","modelVersion":"gemini-3-flash-preview","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"caf\u00e9\n"}]},"finishReason":"STOP"},{"index":1,"finishReason":"SAFETY"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2,"totalTokenCount":5}}"#;
    let error = br#"{"error":{"code":429,"message":"Too many requests"}}"#;
    response::json_roundtrip::<GeminiTextResponseDecoder, GeminiTextResponseEncoder>(body, error);
}

#[test]
fn grounding_round_trips_and_projects_valid_chat_citations() {
    use codec::encoder::Encoder;
    use codec::llm::text::component::TextResponseComponent as C;
    use codec::llm::text::protocol::copenai::response::text::{
        CompatibleOpenAITextResponseDecoder, CompatibleOpenAITextResponseEncoder,
    };
    use codec::llm::text::protocol::gemini::response::text::{
        GeminiTextResponseDecoder, GeminiTextResponseEncoder,
    };

    let body = br#"{"responseId":"resp_1","modelVersion":"gemini","candidates":[{
      "index":0,"content":{"role":"model","parts":[{"text":"Caf\u00e9 rain"}]},
      "finishReason":"STOP",
      "groundingMetadata":{"webSearchQueries":["forecast"],
        "groundingChunks":[{"web":{"uri":"https://example.com/weather","title":"Weather"}}],
        "groundingSupports":[
          {"segment":{"partIndex":0,"startIndex":6,"endIndex":10,"text":"rain"},"groundingChunkIndices":[0,99]},
          {"segment":{"partIndex":0,"startIndex":4,"endIndex":10},"groundingChunkIndices":[0]},
          {"segment":{"partIndex":1,"startIndex":6,"endIndex":10},"groundingChunkIndices":[0]}
        ]},"citationMetadata":{"citationSources":[]}
    }]}"#;
    let gemini_error = br#"{"error":{"code":429,"message":"busy"}}"#;
    response::json_roundtrip::<GeminiTextResponseDecoder, GeminiTextResponseEncoder>(
        body,
        gemini_error,
    );

    let mut chat = CompatibleOpenAITextResponseEncoder::new();
    let mut wire = Vec::new();
    response::decode(
        GeminiTextResponseDecoder::new(),
        body,
        1,
        |mut component| {
            if let C::Metadata(metadata) = &mut component {
                metadata.created = Some(1);
            }
            response::write_component(&mut chat, Some(&mut component), 7, &mut wire);
        },
    )
    .unwrap();
    response::write_component::<C<&str>>(&mut chat, None, 7, &mut wire);
    <_ as Encoder<C<&str>>>::finish(chat).unwrap();
    let actual: serde_json::Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(
        actual["choices"][0]["message"]["annotations"],
        serde_json::json!([
            {"type":"url_citation","url_citation":{"start_index":5,"end_index":9,"url":"https://example.com/weather","title":"Weather"}}
        ])
    );
    assert!(
        actual["choices"][0]["message"]
            .get("groundingMetadata")
            .is_none()
    );
    response::json_roundtrip::<
        CompatibleOpenAITextResponseDecoder,
        CompatibleOpenAITextResponseEncoder,
    >(&wire, br#"{"error":{"code":429,"message":"busy"}}"#);
}

#[cfg(feature = "copy-profile")]
#[test]
fn json_response_profile() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::json::copy_profile::{take_copied_input_bytes, take_staged_output_bytes};
    use codec::llm::text::component::TextResponseComponent;
    use codec::llm::text::protocol::gemini::response::text::{
        GeminiTextResponseDecoder, GeminiTextResponseEncoder,
    };

    let body = br#"{"responseId":"resp_1","modelVersion":"gemini-3-flash-preview","candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"caf\u00e9\n"}]},"finishReason":"STOP"},{"index":1,"finishReason":"SAFETY"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2,"totalTokenCount":5}}"#;
    let decoder = GeminiTextResponseDecoder::new();
    let mut encoder = GeminiTextResponseEncoder::new();
    let mut output = [0; 16 * 1024];
    let mut cursor = 0;
    take_copied_input_bytes();
    take_staged_output_bytes();
    let measurement = request_profile::AllocationMeasurement::start();
    response::decode(decoder, body, 16 * 1024, |mut component| {
        let EncoderStatus::ComponentFinished { written } = encoder
            .next(Some(&mut component), &mut output[cursor..])
            .unwrap()
        else {
            panic!("response exceeded the output buffer");
        };
        cursor += written;
    })
    .unwrap();
    let EncoderStatus::Finished { written } = <_ as Encoder<TextResponseComponent<&str>>>::next(
        &mut encoder,
        None,
        &mut output[cursor..],
    )
    .unwrap() else {
        panic!("response exceeded the output buffer at finalization");
    };
    <_ as Encoder<TextResponseComponent<&str>>>::finish(encoder).unwrap();
    let count = measurement.snapshot();
    drop(measurement);
    let encoded = cursor + written;
    let copied = take_copied_input_bytes();
    let staged = take_staged_output_bytes();
    println!(
        "gemini JSON response (16 KiB): decoder JSON scratch {copied}/{} ({:.2}%); encoder overflow {staged}/{encoded} ({:.2}%); {} allocations, {} reallocations",
        body.len(),
        100.0 * copied as f64 / body.len() as f64,
        100.0 * staged as f64 / encoded as f64,
        count.allocations,
        count.reallocations,
    );
    assert_eq!((count.allocations, count.reallocations), (0, 0));
    assert_eq!(staged, 0);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output[..encoded]).unwrap(),
        serde_json::from_slice::<serde_json::Value>(body).unwrap(),
    );
}

#[test]
fn sse_response_round_trip() {
    use codec::llm::text::protocol::gemini::response::sse::{
        GeminiSseResponseDecoder, GeminiSseResponseEncoder,
    };

    let prefix = concat!(
        ": heartbeat\r\n\r\n",
        "data: {\"responseId\":\"resp_1\",\"modelVersion\":\"gemini-3-flash-preview\",\r\n",
        "data: \"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"caf\\u00e9\"}]}}]}\r\n\r\n",
        "data: {\"candidates\":[{\"index\":0,\"finishReason\":\"STOP\"}]}\n\n",
        "data: {\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":2,\"totalTokenCount\":5}}\n",
    );
    let error = "data: {\"error\":{\"code\":429,\"message\":\"Too many requests\"}}\n\n";
    response::sse_roundtrip::<GeminiSseResponseDecoder, GeminiSseResponseEncoder>(
        prefix, "\n", error, 429,
    );
}

#[cfg(feature = "copy-profile")]
#[test]
fn sse_response_profile() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::json::copy_profile::{take_copied_input_bytes, take_staged_output_bytes};
    use codec::llm::text::component::SSETextResponseComponent;
    use codec::llm::text::protocol::gemini::response::sse::{
        GeminiSseResponseDecoder, GeminiSseResponseEncoder,
    };

    let body = concat!(
        "data: {\"responseId\":\"resp_1\",\"modelVersion\":\"gemini-3-flash-preview\",\"candidates\":[{\"index\":0,\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Hello!\"}]},\"finishReason\":\"STOP\"}]}\n\n",
        "data: {\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":2,\"totalTokenCount\":5}}\n\n",
    ).as_bytes();
    let decoder = GeminiSseResponseDecoder::new();
    let mut encoder = GeminiSseResponseEncoder::new();
    let mut output = [0; 16 * 1024];
    let mut cursor = 0;
    take_copied_input_bytes();
    take_staged_output_bytes();
    let measurement = request_profile::AllocationMeasurement::start();
    response::decode(decoder, body, 16 * 1024, |mut component| {
        let EncoderStatus::ComponentFinished { written } = encoder
            .next(Some(&mut component), &mut output[cursor..])
            .unwrap()
        else {
            panic!("response exceeded the output buffer");
        };
        cursor += written;
    })
    .unwrap();
    let EncoderStatus::Finished { written } = <_ as Encoder<SSETextResponseComponent<&str>>>::next(
        &mut encoder,
        None,
        &mut output[cursor..],
    )
    .unwrap() else {
        panic!("response exceeded the output buffer at finalization");
    };
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
    let count = measurement.snapshot();
    drop(measurement);
    let encoded = cursor + written;
    let copied = take_copied_input_bytes();
    let staged = take_staged_output_bytes();
    println!(
        "gemini SSE response (16 KiB): decoder JSON scratch {copied}/{} ({:.2}%); encoder overflow {staged}/{encoded} ({:.2}%); {} allocations, {} reallocations",
        body.len(),
        100.0 * copied as f64 / body.len() as f64,
        100.0 * staged as f64 / encoded as f64,
        count.allocations,
        count.reallocations,
    );
    assert_eq!((count.allocations, count.reallocations), (0, 0));
    assert_eq!(staged, 0);
    assert_eq!(
        response::events::<GeminiSseResponseDecoder>(&output[..encoded], 16 * 1024).unwrap(),
        response::events::<GeminiSseResponseDecoder>(body, 16 * 1024).unwrap(),
    );
}

#[test]
fn weather_function_request_round_trip() {
    let body = br#"{"systemInstruction":{"parts":[{"text":"You are a helpful assistant."}]},"contents":[{"role":"user","parts":[{"text":"Can you check the weather and analyze the reasoning?"}]},{"role":"model","parts":[{"text":"Check the location first.","thought":true,"thoughtSignature":"opaque"},{"text":"Let me check the weather for you."},{"functionCall":{"name":"get_weather","args":{"location":"Boston, MA"}}}]},{"role":"user","parts":[{"functionResponse":{"name":"get_weather","response":{"temperature":72,"condition":"Sunny"}}}]}],"tools":[{"functionDeclarations":[{"name":"get_weather","description":"Get the current weather.","parametersJsonSchema":{"type":"object","properties":{"location":{"type":"string"}}}}]}],"toolConfig":{"functionCallingConfig":{"mode":"ANY","allowedFunctionNames":["get_weather"]}},"generationConfig":{"maxOutputTokens":1500,"topP":1.0,"topK":50,"stopSequences":["User:"],"responseMimeType":"application/json","responseJsonSchema":{"type":"object","properties":{"temp":{"type":"number"}}},"thinkingConfig":{"thinkingLevel":"HIGH","includeThoughts":true}}}"#;
    request_profile::round_trip(
        "gemini weather function",
        body,
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini-3-flash-preview"),
        GeminiRequestEncoder::new(JsonEncoder::new(), Default::default()),
        13,
    );
}

#[test]
fn parallel_request_preserves_each_signature_and_groups_results() {
    use codec::encoder::{Encoder, EncoderStatus};
    use codec::llm::text::component::{Role, TextRequestComponent as C};

    let body = br#"{"contents":[
      {"role":"model","parts":[
        {"text":"Check both days.","thought":true,"thoughtSignature":"thought-signature"},
        {"text":"I will check."},
        {"functionCall":{"name":"weather","args":{"day":"today"}},"thoughtSignature":"first-signature"},
        {"functionCall":{"name":"weather","args":{"day":"tomorrow"}},"thoughtSignature":"second-signature"},
        {"functionCall":{"id":"call-explicit","name":"weather","args":{"day":"Friday"}}}
      ]},
      {"role":"user","parts":[
        {"functionResponse":{"name":"weather","id":"call-explicit","response":{"value":"Cloudy"}}},
        {"functionResponse":{"name":"weather","response":{"value":"Sunny"}}},
        {"functionResponse":{"name":"weather","response":{"value":"Rain"}}}
      ]}
    ],"tools":[{"functionDeclarations":[{"name":"weather"}]},{"functionDeclarations":[{"name":"forecast"}]}]}"#;
    let mut encoder = GeminiRequestEncoder::new(JsonEncoder::new(), Default::default());
    let mut output = Vec::new();
    let mut ids = Vec::new();
    let mut write = |mut component: Option<&mut C<&str>>| {
        let mut buffer = [0; 7];
        loop {
            match encoder.next(component.as_deref_mut(), &mut buffer).unwrap() {
                EncoderStatus::NeedOutput { written } => {
                    output.extend_from_slice(&buffer[..written])
                }
                EncoderStatus::ComponentFinished { written }
                | EncoderStatus::Finished { written } => {
                    output.extend_from_slice(&buffer[..written]);
                    break;
                }
            }
        }
    };
    response::decode(
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini"),
        body,
        1,
        |mut component| {
            if let C::Message(message) = &component
                && message.role == Role::Tool
            {
                ids.push(message.tool_call_id.unwrap().to_owned());
            }
            write(Some(&mut component));
        },
    )
    .unwrap();
    write(None);
    encoder.finish().unwrap();
    assert_eq!(ids, ["call-explicit", "gemini-local:0", "gemini-local:1"]);
    let actual: serde_json::Value = serde_json::from_slice(&output).unwrap();
    let mut expected: serde_json::Value = serde_json::from_slice(body).unwrap();
    let tools = expected["tools"].as_array_mut().unwrap();
    let mut second = tools.pop().unwrap();
    tools[0]["functionDeclarations"]
        .as_array_mut()
        .unwrap()
        .append(second["functionDeclarations"].as_array_mut().unwrap());
    assert_eq!(actual, expected);
    request_profile::profile_round_trip(
        "gemini parallel tool calls and grouped results",
        body,
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini"),
        GeminiRequestEncoder::new(JsonEncoder::new(), Default::default()),
        6,
        &expected,
        false,
    );
}

#[test]
fn weather_function_response_round_trip() {
    use codec::llm::text::protocol::gemini::response::{sse::*, text::*};

    let body = r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"Let me check the weather for you."},{"functionCall":{"name":"get_weather","id":"call_abc123","args":{"location":"Boston, MA"}},"thoughtSignature":"opaque+/="}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":3,"candidatesTokenCount":2,"totalTokenCount":5}}"#;
    let error = r#"{"error":{"code":429,"message":"Too many requests"}}"#;
    response::json_roundtrip::<GeminiTextResponseDecoder, GeminiTextResponseEncoder>(
        body.as_bytes(),
        error.as_bytes(),
    );
    response::sse_roundtrip::<GeminiSseResponseDecoder, GeminiSseResponseEncoder>(
        &format!("data: {body}\n"),
        "\n",
        &format!("data: {error}\n\n"),
        429,
    );
}

#[test]
fn sse_response_preserves_multiple_candidates() {
    use codec::llm::text::component::Collection;
    use codec::llm::text::protocol::gemini::response::sse::{
        GeminiSseResponseDecoder, GeminiSseResponseEncoder,
    };

    let prefix = concat!(
        r#"data: {"responseId":"resp_1","candidates":[{"index":2,"content":{"role":"model","parts":[{"text":"First choice"},{"functionCall":{"id":"call_1","name":"weather","args":{"day":"today"}},"thoughtSignature":"first-signature"},{"functionCall":{"id":"call_2","name":"weather","args":{"day":"tomorrow"}}}]},"finishReason":"STOP"},{"index":5,"content":{"role":"model","parts":[{"text":"Second choice"}]},"finishReason":"MAX_TOKENS"}]}"#,
        "\n\n"
    );
    let end = "data: {\"usageMetadata\":{\"promptTokenCount\":3,\"candidatesTokenCount\":2,\"totalTokenCount\":5}}\n\n";
    response::sse_roundtrip::<GeminiSseResponseDecoder, GeminiSseResponseEncoder>(
        &format!("{prefix}{}", end.trim_end()),
        "\n\n",
        "data: {\"error\":{\"code\":429,\"message\":\"busy\"}}\n\n",
        429,
    );
    let events =
        response::events::<GeminiSseResponseDecoder>(format!("{prefix}{end}").as_bytes(), 1)
            .unwrap();
    let Some(Collection::Owned(choices)) = events[0].choices() else {
        panic!("expected multiple choices");
    };
    assert_eq!(
        choices
            .iter()
            .map(|choice| (choice.index, choice.finish_reason.as_deref()))
            .collect::<Vec<_>>(),
        [(2, Some("stop")), (5, Some("length"))]
    );
}

#[test]
fn signed_function_request_round_trip() {
    let body = br#"{"contents":[{"role":"user","parts":[{"text":"Check the weather in Boston."}]},{"role":"model","parts":[{"functionCall":{"id":"call_abc123","name":"get_weather","args":{"location":"Boston, MA"}},"thoughtSignature":"opaque+/="}]}]}"#;
    request_profile::round_trip(
        "gemini signed function",
        body,
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini-3-flash-preview"),
        GeminiRequestEncoder::new(JsonEncoder::new(), Default::default()),
        3,
    );
}

#[test]
fn signature_must_match_the_decoded_call() {
    use codec::encoder::Encoder;
    use codec::llm::text::component::{Collection, ReasoningDetailContent, TextRequestComponent};
    use codec::llm::text::protocol::gemini::request::RequestEncodeError;

    let body = br#"{"contents":[{"role":"model","parts":[{"functionCall":{"id":"call_abc123","name":"get_weather"},"thoughtSignature":"opaque+/="}]}]}"#;
    let mut components = Vec::new();
    response::decode(
        GeminiRequestDecoder::new(JsonDecoder::new(), "gemini"),
        body,
        1,
        |component| {
            components.push(component.into_owned());
        },
    )
    .unwrap();
    let [model, message] = components.as_mut_slice() else {
        panic!("expected model and message");
    };
    let TextRequestComponent::Message(message_data) = message else {
        panic!("expected message");
    };
    let Some(Collection::Single(detail)) = &message_data.reasoning_details else {
        panic!("expected signature detail");
    };
    assert_eq!(detail.id.as_deref(), Some("call_abc123"));
    assert_eq!(detail.index, Some(0));
    assert!(
        matches!(&detail.content, ReasoningDetailContent::Encrypted { data } if data == "opaque+/=")
    );

    let mut mismatched = message.clone();
    let TextRequestComponent::Message(message_data) = &mut mismatched else {
        unreachable!()
    };
    let Some(Collection::Single(detail)) = &mut message_data.reasoning_details else {
        unreachable!()
    };
    detail.id = Some("another_call".into());

    let mut encoder = GeminiRequestEncoder::new(JsonEncoder::new(), Default::default());
    let mut output = [0; 4096];
    encoder.next(Some(model), &mut output).unwrap();
    assert!(matches!(
        encoder.next(Some(&mut mismatched), &mut output),
        Err(RequestEncodeError::InvalidState)
    ));
}
