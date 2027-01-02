use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tonic::{Request, Status, service::Interceptor};

#[derive(Clone)]
pub struct PasswordAuth([u8; 32]);

impl PasswordAuth {
    pub fn new(password: &str) -> Result<Self, &'static str> {
        let token = password.trim_end_matches('=');
        if token.is_empty()
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
        {
            return Err("SLATEDB_PASSWORD must be a nonempty bearer token");
        }
        Ok(Self(Sha256::digest(password.as_bytes()).into()))
    }
}

impl Interceptor for PasswordAuth {
    fn call(&mut self, mut request: Request<()>) -> Result<Request<()>, Status> {
        let values = request.metadata().get_all("authorization");
        let mut values = values.iter();
        let credential = values.next().filter(|_| values.next().is_none());
        let valid = credential
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .is_some_and(|(_, token)| {
                let digest: [u8; 32] =
                    Sha256::digest(token.trim_start_matches(' ').as_bytes()).into();
                bool::from(self.0.ct_eq(&digest))
            });
        if !valid {
            return Err(Status::unauthenticated(
                "valid bearer credentials are required",
            ));
        }
        request.metadata_mut().remove("authorization");
        Ok(request)
    }
}
