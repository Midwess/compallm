#[path = "support/request_profile.rs"]
mod request_profile;

use codec::json::{JsonDecoder, JsonEncoder};
use codec::llm::text::protocol::gemini::request::{GeminiRequestDecoder, GeminiRequestEncoder};

#[test]
fn request_round_trip() {
    let body = br#"{"systemInstruction":{"parts":[{"text":"Answer briefly."}]},"contents":[{"role":"user","parts":[{"text":"Say hello."}]},{"role":"model","parts":[{"text":"Hello!"}]}]}"#;
    request_profile::round_trip(
        "gemini",
        body,
        GeminiRequestDecoder::new(JsonDecoder::new(), "model"),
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
