#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum ProviderUsageStatus {
    Unspecified = 0,
    InProgress = 1,
    Succeeded = 2,
    /// The router captured an error, such as a provider timeout.
    RequestError = 3,
    Cancelled = 4,
    Incomplete = 5,
}
