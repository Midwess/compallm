use codec::decoder::{Decoder, DecoderStatus};
use codec::encoder::{Encoder, EncoderError, EncoderStatus};
use codec::llm::text::component::{
    SSETextResponseComponent as Stream, TextResponseComponent as Text,
};
use serde_json::Value;
use std::{fmt::Debug, io::Read};

pub const WINDOWS: [(usize, usize); 3] = [(1, 1), (17, 11), (16 * 1024, 16 * 1024)];

pub fn decode<D: Decoder + 'static>(
    mut decoder: D,
    mut source: &[u8],
    read_size: usize,
    mut on_component: impl for<'a> FnMut(D::Component<'a>),
) -> Result<(), D::Error> {
    let mut buffer = [0; 16 * 1024];
    'read: loop {
        let count = source.read(&mut buffer[..read_size]).unwrap();
        let mut input = &buffer[..count];
        loop {
            match decoder.next(&mut input, count == 0)? {
                DecoderStatus::Component(component) => on_component(component),
                DecoderStatus::NeedInput => {
                    assert!(input.is_empty() && count != 0);
                    break;
                }
                DecoderStatus::Finished => {
                    assert!(input.is_empty() && source.is_empty());
                    break 'read;
                }
            }
        }
    }
    decoder.finish()
}

pub fn write_component<C>(
    encoder: &mut impl Encoder<C, Error = EncoderError>,
    mut component: Option<&mut C>,
    write_size: usize,
    wire: &mut Vec<u8>,
) {
    let mut buffer = [0; 16 * 1024];
    loop {
        match encoder
            .next(component.as_deref_mut(), &mut buffer[..write_size])
            .unwrap()
        {
            EncoderStatus::NeedOutput { written } => {
                assert!(written > 0);
                wire.extend_from_slice(&buffer[..written]);
            }
            EncoderStatus::ComponentFinished { written } if component.is_some() => {
                wire.extend_from_slice(&buffer[..written]);
                return;
            }
            EncoderStatus::Finished { written } if component.is_none() => {
                wire.extend_from_slice(&buffer[..written]);
                return;
            }
            status => panic!("unexpected encoder status: {status:?}"),
        }
    }
}

fn transcode<D, E>(source: &[u8], (read_size, write_size): (usize, usize)) -> Vec<u8>
where
    D: Decoder + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<D::Component<'a>, Error = EncoderError> + Default,
{
    let mut wire = Vec::with_capacity(write_size);
    let mut encoder = E::default();
    let decoder = D::default();
    #[cfg(feature = "copy-profile")]
    let measurement = (read_size == WINDOWS[2].0).then(|| {
        use codec::json::copy_profile::*;
        take_copied_input_bytes();
        take_staged_output_bytes();
        crate::request_profile::AllocationMeasurement::start()
    });
    decode(decoder, source, read_size, |mut component| {
        write_component(&mut encoder, Some(&mut component), write_size, &mut wire);
    })
    .unwrap();
    write_component(&mut encoder, None, write_size, &mut wire);
    encoder.finish().unwrap();
    #[cfg(feature = "copy-profile")]
    if let Some(measurement) = measurement {
        use codec::json::copy_profile::*;
        let count = measurement.snapshot();
        drop(measurement);
        let copied = take_copied_input_bytes();
        let staged = take_staged_output_bytes();
        let profile = std::any::type_name::<D>().rsplit("::").next().unwrap();
        println!(
            "{profile} response: {copied}/{} capture bytes ({:.2}%); {staged}/{} staged output bytes; {} allocations, {} reallocations",
            source.len(),
            100.0 * copied as f64 / source.len() as f64,
            wire.len(),
            count.allocations,
            count.reallocations
        );
    }
    wire
}

pub fn json_roundtrip<D, E>(body: &[u8], error: &[u8])
where
    D: for<'a> Decoder<Component<'a> = Text<&'a str>> + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<Text<&'a str>, Error = EncoderError> + Default,
{
    for source in [body, error] {
        let expected: Value = serde_json::from_slice(source).unwrap();
        for window in WINDOWS {
            let wire = transcode::<D, E>(source, window);
            let actual: Value = serde_json::from_slice(&wire).unwrap();
            assert_eq!(actual, expected, "windows: {window:?}");
            decode(D::default(), &wire, 7, |_| {}).unwrap();
        }
        assert!(decode(D::default(), &source[..source.len() - 1], 7, |_| {}).is_err());
    }
}

pub fn events<D>(source: &[u8], read_size: usize) -> Result<Vec<Stream>, D::Error>
where
    D: for<'a> Decoder<Component<'a> = Stream<&'a str>> + Default + 'static,
{
    let mut events = Vec::new();
    decode(D::default(), source, read_size, |component| {
        events.push(component.into_owned());
    })?;
    Ok(events)
}

#[allow(dead_code)]
pub fn sse_roundtrip<D, E>(prefix: &str, stop: &str, error: &str, error_code: u32)
where
    D: for<'a> Decoder<Component<'a> = Stream<&'a str>> + Default + 'static,
    D::Error: Debug,
    for<'a> E: Encoder<Stream<&'a str>, Error = EncoderError> + Default,
{
    assert!(events::<D>(prefix.as_bytes(), 7).is_err());
    for (source, expected_error) in [
        (format!("{prefix}{stop}"), None),
        (error.into(), Some(error_code)),
    ] {
        let expected = events::<D>(source.as_bytes(), 7).unwrap();
        assert_eq!(
            expected.last().unwrap().error().map(|error| error.code),
            expected_error
        );
        if expected_error.is_none() {
            assert_eq!(expected.last().unwrap().usage().unwrap().total_tokens, 5);
        }
        for window in WINDOWS {
            let wire = transcode::<D, E>(source.as_bytes(), window);
            let actual = events::<D>(&wire, 7).unwrap();
            assert_eq!(actual, expected, "windows: {window:?}");
        }
    }
}
