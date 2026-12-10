/// Events in the lifecycle of a router connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    HeaderReceived,
    Decode,
    Connected,
}
