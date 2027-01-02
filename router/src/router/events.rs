/// Events in the lifecycle of a router connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    HeaderReceived,
    DecodeRequest,
    SelectProvider,
    ForwardRequest,
    SelectResponseCodec,
    ForwardResponse,
    UsageReceived,
    RecordUsage,
    StoreUsage,
}
