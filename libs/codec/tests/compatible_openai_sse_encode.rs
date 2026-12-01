use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::{Collection, SSETextResponseComponent};
use codec::llm::text::protocol::copenai::response::sse::{
    CompatibleOpenAISseResponseDecoder, CompatibleOpenAISseResponseEncoder,
};
use serde::Serialize;

#[test]
fn roundtrips_borrowed_chunks_with_partial_output() {
    let mut input = concat!(
        "data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hello\\nworld\",\"tool_calls\":[{\"index\":0,\"type\":\"function\",\"function\":{\"arguments\":\"{\\\"x\"}}],\"reasoning_details\":[{\"type\":\"reasoning.summary\",\"summary\":\"brief\"}]}}]}\n\n",
        "data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[\n",
        "data: {\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"},{\"index\":1,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3}}\n\n",
        "data: [DONE]\n\n",
    ).as_bytes();
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut encoder = CompatibleOpenAISseResponseEncoder::new();
    let mut wire = Vec::new();
    while let DecoderStatus::Component(mut chunk) = decoder.next(&mut input, true).unwrap() {
        write_chunk::<_, 1>(&mut encoder, &mut chunk, &mut wire);
    }
    decoder.finish().unwrap();
    finish_stream::<&str, 1>(&mut encoder, &mut wire);
    <_ as Encoder<SSETextResponseComponent<&str>>>::finish(encoder).unwrap();
    assert_eq!(wire.iter().filter(|&&byte| byte == b'\n').count(), 6);
    assert!(wire.ends_with(b"data: [DONE]\n\n"));

    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input = wire.as_slice();
    let DecoderStatus::Component(first) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    let Some(Collection::Single(choice)) = first.choices() else {
        panic!()
    };
    let Some(Collection::Single(call)) = &choice.output.tool_calls else {
        panic!()
    };
    assert_eq!(call.arguments, Some("{\"x"));
    assert!(matches!(
        choice.output.reasoning_details,
        Some(Collection::Single(_))
    ));
    let DecoderStatus::Component(second) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert!(matches!(second.choices(), Some(Collection::View(_))));
    assert_eq!(second.usage().unwrap().total_tokens, 3);
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
    decoder.finish().unwrap();
}

#[test]
fn provider_error_ends_stream_without_success_marker() {
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input = b"data: {\"id\":\"gen-1\",\"created\":1,\"model\":\"test\",\"choices\":[],\"error\":{\"code\":502,\"message\":\"disconnected\"}}\n\n".as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    let mut chunk = chunk.into_owned();
    let mut encoder = CompatibleOpenAISseResponseEncoder::new();
    let mut wire = Vec::new();
    assert_eq!(
        encoder.next(Some(&mut chunk), &mut []).unwrap(),
        EncoderStatus::NeedOutput { written: 0 }
    );
    assert_eq!(
        <_ as Encoder<SSETextResponseComponent>>::next(&mut encoder, None, &mut []),
        Err(EncoderError::InvalidState)
    );
    write_chunk::<_, 16>(&mut encoder, &mut chunk, &mut wire);
    assert_eq!(
        encoder.next(Some(&mut chunk), &mut []),
        Err(EncoderError::InvalidState)
    );
    finish_stream::<String, 16>(&mut encoder, &mut wire);
    <_ as Encoder<SSETextResponseComponent>>::finish(encoder).unwrap();
    assert!(!wire.ends_with(b"data: [DONE]\n\n"));
    let mut decoder = CompatibleOpenAISseResponseDecoder::new();
    let mut input = wire.as_slice();
    let DecoderStatus::Component(chunk) = decoder.next(&mut input, true).unwrap() else {
        panic!()
    };
    assert_eq!(chunk.error().unwrap().code, 502);
    assert!(matches!(
        decoder.next(&mut input, true),
        Ok(DecoderStatus::Finished)
    ));
}

fn write_chunk<S: Serialize + AsRef<str>, const N: usize>(
    encoder: &mut CompatibleOpenAISseResponseEncoder,
    chunk: &mut SSETextResponseComponent<S>,
    wire: &mut Vec<u8>,
) {
    let mut output = [0; N];
    loop {
        match encoder.next(Some(chunk), &mut output).unwrap() {
            EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
            EncoderStatus::ComponentFinished { written } => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            EncoderStatus::Finished { .. } => panic!(),
        }
    }
}

fn finish_stream<S: Serialize + AsRef<str>, const N: usize>(
    encoder: &mut CompatibleOpenAISseResponseEncoder,
    wire: &mut Vec<u8>,
) {
    let mut output = [0; N];
    loop {
        match <_ as Encoder<SSETextResponseComponent<S>>>::next(encoder, None, &mut output).unwrap()
        {
            EncoderStatus::NeedOutput { written } => wire.extend_from_slice(&output[..written]),
            EncoderStatus::Finished { written } => {
                wire.extend_from_slice(&output[..written]);
                break;
            }
            EncoderStatus::ComponentFinished { .. } => panic!(),
        }
    }
}
