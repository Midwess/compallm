//! Authentication workflows and the token claims they operate on.

pub mod error;
pub mod service;
pub mod session;
pub mod token;

pub use error::AuthError;
pub use service::{AuthService, TokenLifetimes};
pub use session::{Session, SessionMetadata};
pub use token::{
    AccessToken, EmailOtpAccessToken, EncryptedAccessToken, EncryptedToken, LlmToken, RefreshToken,
    TokenValidity, UserAccessToken,
};
pub use token::{EmailOtpChallenge, IssuedEmailOtp, UserTokens};

pub mod passkey;

pub use token::{AuthenticationPurpose, IssuedPasskeyChange, PasskeyChangeToken};
