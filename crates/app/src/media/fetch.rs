//! HTTP GET for previews: reqwest on the desktop, the gateway's /media proxy in the browser.

use url::Url;

/// HTML is only read for its OpenGraph tags.
pub const MAX_HTML_BYTES: usize = 512 * 1024;

pub struct Fetched {
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

impl Fetched {
    pub fn mime(&self) -> &str {
        self.content_type
            .as_deref()
            .and_then(|t| t.split(';').next())
            .map(str::trim)
            .unwrap_or("")
    }
}

#[cfg(not(target_family = "wasm"))]
pub async fn fetch(url: Url, max_bytes: u64, _gateway: String) -> Result<Fetched, String> {
    crate::net::native::RUNTIME
        .spawn(native::get(url, max_bytes))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(not(target_family = "wasm"))]
mod native {
    use std::sync::LazyLock;
    use std::time::Duration;

    use rustls::ClientConfig;
    use rustls_platform_verifier::BuilderVerifierExt as _;
    use url::Url;

    use super::{Fetched, MAX_HTML_BYTES};

    static CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
        let mut tls = ClientConfig::builder()
            .with_platform_verifier()
            .map_err(|e| e.to_string())?
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::limited(5))
            .user_agent(concat!("yap/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())
    });

    pub async fn get(url: Url, max_bytes: u64) -> Result<Fetched, String> {
        let client = CLIENT.as_ref().map_err(Clone::clone)?;
        let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut fetched = Fetched {
            content_type,
            bytes: Vec::new(),
        };
        let mime = fetched.mime().to_ascii_lowercase();
        let is_html = mime == "text/html" || mime == "application/xhtml+xml";
        let limit = if is_html {
            MAX_HTML_BYTES
        } else if mime.starts_with("image/")
            || mime.is_empty()
            || mime == "application/octet-stream"
        {
            usize::try_from(max_bytes).unwrap_or(usize::MAX)
        } else {
            // Video and other files: the type is enough.
            return Ok(fetched);
        };
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if chunk.len() > limit - fetched.bytes.len() {
                if !is_html {
                    return Err(format!("Larger than {} MB", max_bytes / (1024 * 1024)));
                }
                fetched
                    .bytes
                    .extend_from_slice(&chunk[..limit - fetched.bytes.len()]);
                break;
            }
            fetched.bytes.extend_from_slice(&chunk);
        }
        Ok(fetched)
    }
}

#[cfg(target_family = "wasm")]
pub async fn fetch(url: Url, max_bytes: u64, gateway: String) -> Result<Fetched, String> {
    if gateway.trim().is_empty() {
        return Err("Set a gateway URL in Settings to load previews".into());
    }
    let encoded: String = url::form_urlencoded::byte_serialize(url.as_str().as_bytes()).collect();
    let proxy = format!("{}/media?url={encoded}", gateway.trim_end_matches('/'));
    let response = gloo_net::http::Request::get(&proxy)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    match response.status() {
        200 => {}
        415 => {
            return Ok(Fetched {
                content_type: Some("application/octet-stream".into()),
                bytes: Vec::new(),
            });
        }
        status => return Err(format!("HTTP {status}")),
    }
    let content_type = response.headers().get("content-type");
    let mut fetched = Fetched {
        content_type,
        bytes: response.binary().await.map_err(|e| e.to_string())?,
    };
    if fetched.mime().eq_ignore_ascii_case("text/html") {
        fetched.bytes.truncate(MAX_HTML_BYTES);
    } else if fetched.bytes.len() as u64 > max_bytes {
        return Err(format!("Larger than {} MB", max_bytes / (1024 * 1024)));
    }
    Ok(fetched)
}
