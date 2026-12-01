#[path = "support/allocation.rs"]
mod allocation;

use allocation::AllocationMeasurement;
use codec::decoder::{Decoder, DecoderStatus};
use codec::llm::text::protocol::copenai::response::sse::CompatibleOpenAISseResponseDecoder;

const EVENTS: [(&str, &str); 5] = [
    (
        "role",
        r#"{"id":"gen-1","created":1,"model":"demo","choices":[{"index":0,"delta":{"role":"assistant"}}]}"#,
    ),
    (
        "text",
        r#"{"id":"gen-1","created":1,"model":"demo","choices":[{"index":0,"delta":{"content":"Hello!"}}]}"#,
    ),
    (
        "tool",
        r#"{"id":"gen-1","created":1,"model":"demo","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"x\":"}}]}}]}"#,
    ),
    (
        "finish",
        r#"{"id":"gen-1","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
    ),
    (
        "usage",
        r#"{"id":"gen-1","created":1,"model":"demo","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6}}"#,
    ),
];

#[test]
fn measures_sse_response() {
    for size in [1, 16, 16 * 1024] {
        let measurement = AllocationMeasurement::start();
        let mut decoder = CompatibleOpenAISseResponseDecoder::new();
        let construction = measurement.snapshot();
        drop(measurement);
        println!("buffer={size} construction={construction:?}");

        for (name, json) in EVENTS {
            let wire = format!("data: {json}\n\n");
            let measurement = AllocationMeasurement::start();
            let mut components = 0;
            for mut input in wire.as_bytes().chunks(size) {
                let status = decoder.next(&mut input, false).unwrap();
                if let DecoderStatus::Component(component) = status {
                    components += 1;
                    std::hint::black_box(component);
                }
                assert!(input.is_empty());
            }
            let processing = measurement.snapshot();
            drop(measurement);
            assert_eq!(components, 1);
            assert_eq!(processing.allocations + processing.reallocations, 0);
            println!(
                "buffer={size} event={name} json={} wire={} processing={processing:?}",
                json.len(),
                wire.len()
            );
        }

        let mut done = b"data: [DONE]\n\n".as_slice();
        assert!(matches!(
            decoder.next(&mut done, true),
            Ok(DecoderStatus::Finished)
        ));
        decoder.finish().unwrap();
    }
}
