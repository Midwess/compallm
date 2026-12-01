#[path = "allocation.rs"]
mod allocation;

pub use allocation::AllocationMeasurement;
use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderStatus};
use codec::llm::text::component::TextRequestComponent;
use std::fmt::Debug;

pub fn round_trip<D, E>(protocol: &str, body: &[u8], decoder: D, mut encoder: E, components: usize)
where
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
    codec::json::copy_profile::take_copied_input_bytes();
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
        assert_eq!(copied, 0);
        println!(
            "{protocol} request (16 KiB): {copied}/{} copied ({:.2}%); {} allocations, {} reallocations, {} bytes requested",
            body.len(),
            100.0 * copied as f64 / body.len() as f64,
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
    assert_eq!((count.allocations, count.reallocations), (0, 0));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output[..cursor + written]).unwrap(),
        serde_json::from_slice::<serde_json::Value>(body).unwrap(),
    );
}
