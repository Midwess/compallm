use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::{SSETextResponseComponent, TextResponseComponent};
use codec::llm::text::protocol::openai_completion::response::{sse::*, text::*};

#[test]
fn roundtrips_standard_chat_text_and_sse() {
    let mut input = br#"{"object":"chat.completion","created":1,"model":"demo","id":"chat_1","choices":[{"index":0,"message":{"role":"assistant","content":"hello"},"finish_reason":"stop"}]}"#.as_slice();
    let mut decoder = OpenAICompletionTextResponseDecoder::new();
    let mut encoder = OpenAICompletionTextResponseEncoder::new();
    let mut output = [0; 1024];
    let mut total = 0;
    while let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() {
        let EncoderStatus::ComponentFinished { written } = encoder
            .next(Some(&mut component), &mut output[total..])
            .unwrap()
        else {
            panic!()
        };
        total += written;
    }
    let EncoderStatus::Finished { written } =
        <_ as Encoder<TextResponseComponent<&str>>>::next(&mut encoder, None, &mut output[total..])
            .unwrap()
    else {
        panic!()
    };
    let body: serde_json::Value = serde_json::from_slice(&output[..total + written]).unwrap();
    assert_eq!(body["choices"][0]["message"]["content"], "hello");
    decoder.finish().unwrap();
    <_ as Encoder<TextResponseComponent<&str>>>::finish(encoder).unwrap();

    let mut input = b"data: {\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"demo\",\"id\":\"chat_1\",\"choices\":[],\"usage\":{\"prompt_tokens\":2,\"completion_tokens\":1,\"total_tokens\":3}}\n\ndata: [DONE]\n\n".as_slice();
    let mut decoder = OpenAICompletionSseResponseDecoder::new();
    let mut encoder = OpenAICompletionSseResponseEncoder::new();
    let DecoderStatus::Component(mut component) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert!(component.choices().is_none_or(|choices| choices.is_empty()));
    let EncoderStatus::ComponentFinished { written } =
        encoder.next(Some(&mut component), &mut output).unwrap()
    else {
        panic!()
    };
    let EncoderStatus::Finished { written: end } =
        <_ as Encoder<SSETextResponseComponent<&str>>>::next(
            &mut encoder,
            None,
            &mut output[written..],
        )
        .unwrap()
    else {
        panic!()
    };
    assert!(output[..written + end].ends_with(b"data: [DONE]\n\n"));
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
}
