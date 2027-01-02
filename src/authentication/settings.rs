use serde::Deserialize;

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PwpAuthenticationMethod {
    /// A static, pre-configured bearer token (stored as a SHA-256 hash).
    StaticToken,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub struct PwpAuthenticationSettings {
    /// Which authentication method to apply. When unset, no authentication
    /// is applied.
    pub method: PwpAuthenticationMethod,

    /// Settings for the `static-token` authentication method.
    /// Required when `method = "static-token"` is selected.
    #[serde(default)]
    pub static_token: Option<PwpStaticTokenAuthenticationSettings>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub struct PwpStaticTokenAuthenticationSettings {
    /// Hex-encoded SHA-256 hash of the bearer token.
    pub hash: String,
}
