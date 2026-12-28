use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Messages must never contain a full URL: RPC URLs carry the user's API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Connection, TLS or timeout problem.
    Network(String),
    /// Non-2xx status with a trimmed body.
    Http { status: u16, host: String, body: String },
    /// JSON-RPC error object.
    Rpc { code: i64, message: String },
    /// The answer did not have the expected shape.
    Decode(String),
    /// Anything else, in words fit for the user.
    Other(String),
}

impl Error {
    pub fn decode(m: impl fmt::Display) -> Self {
        Self::Decode(m.to_string())
    }
    pub fn other(m: impl fmt::Display) -> Self {
        Self::Other(m.to_string())
    }
    pub fn is_rate_limit(&self) -> bool {
        match self {
            Self::Http { status, .. } => *status == 429,
            Self::Rpc { code, message } => {
                let m = message.to_ascii_lowercase();
                *code == -32005 || *code == -32011 || m.contains("rate limit") || m.contains("too many requests")
            }
            _ => false,
        }
    }
    /// The request was too big or used too much gas: split it and retry. Never read this as "empty".
    pub fn wants_split(&self) -> bool {
        let (Self::Rpc { message: m, .. } | Self::Http { body: m, .. }) = self else { return false };
        let m = m.to_ascii_lowercase();
        ["out of gas", "gas required exceeds", "body size", "exceeding limit", "initcode", "code size", "codesize",
         "contractsizelimit", "too large", "response size", "gas limit"]
            .iter()
            .any(|p| m.contains(p))
            || matches!(self, Self::Http { status: 413, .. })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(m) => write!(f, "네트워크 오류: {m}"),
            Self::Http { status, host, .. } => write!(f, "{host} 응답 오류 ({status})"),
            Self::Rpc { code, message } => write!(f, "RPC 오류 {code}: {message}"),
            Self::Decode(m) => write!(f, "응답 해석 실패: {m}"),
            Self::Other(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for Error {}

/// Replaces every word that holds a URL.
pub fn without_urls(text: &str) -> String {
    if !text.contains("://") {
        return text.to_owned();
    }
    text.split(' ').map(|w| if w.contains("://") { "(URL)" } else { w }).collect::<Vec<_>>().join(" ")
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Decode(e.to_string())
    }
}
