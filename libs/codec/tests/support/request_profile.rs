#[path = "allocation.rs"]
mod allocation;

pub use allocation::AllocationMeasurement;
use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::TextRequestComponent;
use std::fmt::Debug;

#[allow(dead_code)]
pub fn assert_fragmented_matches<D>(body: &[u8], decoder: impl Fn() -> D)
where
    D: for<'a> Decoder<Component<'a> = TextRequestComponent<&'a str>> + 'static,
    D::Error: Debug,
{
    let collect = |chunk| {
        let mut decoder = decoder();
        let mut components = Vec::new();
        let mut chunks = body.chunks(chunk).peekable();
        while let Some(mut input) = chunks.next() {
            let eof = chunks.peek().is_none();
            loop {
                match decoder.next(&mut input, eof).unwrap() {
                    DecoderStatus::Component(component) => components.push(component.into_owned()),
                    DecoderStatus::NeedInput => {
                        assert!(input.is_empty() && !eof);
                        break;
                    }
                    DecoderStatus::Finished => {
                        assert!(input.is_empty() && eof);
                        decoder.finish().unwrap();
                        return components;
                    }
                }
            }
        }
        panic!("decoder did not finish");
    };
    assert_eq!(collect(1), collect(16 * 1024));
}

pub fn round_trip<D, E>(protocol: &str, body: &[u8], decoder: D, encoder: E, components: usize)
where
    D: for<'a> Decoder<Component<'a> = TextRequestComponent<&'a str>> + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<TextRequestComponent<&'a str>>,
    for<'a> <E as Encoder<TextRequestComponent<&'a str>>>::Error: Debug,
{
    round_trip_with_expected(
        protocol,
        body,
        decoder,
        encoder,
        components,
        &serde_json::from_slice(body).unwrap(),
    );
}

pub fn round_trip_with_expected<D, E>(
    protocol: &str,
    body: &[u8],
    decoder: D,
    encoder: E,
    components: usize,
    expected: &serde_json::Value,
) where
    D: for<'a> Decoder<Component<'a> = TextRequestComponent<&'a str>> + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<TextRequestComponent<&'a str>>,
    for<'a> <E as Encoder<TextRequestComponent<&'a str>>>::Error: Debug,
{
    profile_round_trip(protocol, body, decoder, encoder, components, expected, true);
}

#[allow(dead_code)]
pub fn profile_round_trip<D, E>(
    protocol: &str,
    body: &[u8],
    decoder: D,
    mut encoder: E,
    components: usize,
    expected: &serde_json::Value,
    assert_no_allocations: bool,
) where
    D: for<'a> Decoder<Component<'a> = TextRequestComponent<&'a str>> + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<TextRequestComponent<&'a str>>,
    for<'a> <E as Encoder<TextRequestComponent<&'a str>>>::Error: Debug,
{
    let mut input_buffer = [0; 16 * 1024];
    let mut output = [0; 16 * 1024];
    let mut source = body;
    let mut cursor = 0;
    let mut seen = 0;
    let mut decoder = decoder;
    #[cfg(feature = "copy-profile")]
    {
        codec::json::copy_profile::take_copied_input_bytes();
        codec::json::copy_profile::take_normalized_input_bytes();
        codec::json::copy_profile::take_staged_output_bytes();
    }
    let measurement = AllocationMeasurement::start();
    'reads: loop {
        let size = source.len().min(input_buffer.len());
        let (chunk, rest) = source.split_at(size);
        source = rest;
        input_buffer[..size].copy_from_slice(chunk);
        let mut input = &input_buffer[..size];
        loop {
            match decoder.next(&mut input, source.is_empty()).unwrap() {
                DecoderStatus::Component(mut component) => {
                    let EncoderStatus::ComponentFinished { written } = encoder
                        .next(Some(&mut component), &mut output[cursor..])
                        .unwrap()
                    else {
                        panic!("request output exceeded the test buffer");
                    };
                    cursor += written;
                    seen += 1;
                }
                DecoderStatus::NeedInput => {
                    assert!(input.is_empty() && !source.is_empty());
                    break;
                }
                DecoderStatus::Finished => {
                    assert!(input.is_empty() && source.is_empty());
                    break 'reads;
                }
            }
        }
    }
    decoder.finish().unwrap();
    let EncoderStatus::Finished { written } = encoder.next(None, &mut output[cursor..]).unwrap()
    else {
        panic!("request output exceeded the test buffer at finalization");
    };
    encoder.finish().unwrap();
    let count = measurement.snapshot();
    drop(measurement);
    #[cfg(feature = "copy-profile")]
    {
        let copied = codec::json::copy_profile::take_copied_input_bytes();
        let normalized = codec::json::copy_profile::take_normalized_input_bytes();
        let staged = codec::json::copy_profile::take_staged_output_bytes();
        assert_eq!(
            copied, 0,
            "contiguous {protocol} request copied into capture scratch"
        );
        println!(
            "{protocol} encoder overflow: {staged}/{} bytes staged",
            cursor + written
        );
        assert_eq!(staged, 0);
        println!(
            "{protocol} request (16 KiB): {copied} capture bytes + {normalized} normalized input bytes / {} ({:.2}%); {} allocations, {} reallocations, {} bytes requested",
            body.len(),
            100.0 * (copied + normalized) as f64 / body.len() as f64,
            count.allocations,
            count.reallocations,
            count.requested_bytes,
        );
    }
    #[cfg(not(feature = "copy-profile"))]
    println!(
        "{protocol} request (16 KiB): {} allocations, {} reallocations, {} bytes requested; enable copy-profile for copy ratio",
        count.allocations, count.reallocations, count.requested_bytes,
    );
    assert_eq!(seen, components);
    if assert_no_allocations {
        assert_eq!((count.allocations, count.reallocations), (0, 0));
    }
    assert_eq!(
        &serde_json::from_slice::<serde_json::Value>(&output[..cursor + written]).unwrap(),
        expected,
    );
}
