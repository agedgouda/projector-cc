//! The built game (`dist/` from scripts/build-web.sh), loaded into memory at
//! startup. Only the files listed here are served, so no path from a request
//! ever reaches the file system.

use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io, path::Path};

/// Served name and content type. Text files have .br/.gz copies next to them.
const FILES: [(&str, &str); 18] = [
    ("index.html", "text/html; charset=utf-8"),
    ("mq_js_bundle.js", "text/javascript; charset=utf-8"),
    ("golf-client.wasm", "application/wasm"),
    ("hole.webp", "image/webp"),
    ("hole2.webp", "image/webp"),
    ("sail.webp", "image/webp"),
    ("final.webp", "image/webp"),
    ("final2.webp", "image/webp"),
    ("og.png", "image/png"),
    ("logo.png", "image/png"),
    ("putt.mp3", "audio/mpeg"),
    ("cup.mp3", "audio/mpeg"),
    ("wall.mp3", "audio/mpeg"),
    ("clap.mp3", "audio/mpeg"),
    ("applause.mp3", "audio/mpeg"),
    ("aww.mp3", "audio/mpeg"),
    // For the page's result screen; the game has its own copies built in.
    ("GolfSerif-Bold.ttf", "font/ttf"),
    ("PlusJakartaSans.woff2", "font/woff2"),
];

struct Asset {
    content_type: &'static str,
    plain: Vec<u8>,
    br: Option<Vec<u8>>,
    gz: Option<Vec<u8>>,
    etag: HeaderValue,
}

pub struct Assets {
    files: HashMap<&'static str, Asset>,
}

impl Assets {
    pub fn load(dir: &Path) -> io::Result<Self> {
        let mut files = HashMap::new();
        for (name, content_type) in FILES {
            let read = |suffix: &str| std::fs::read(dir.join(format!("{name}{suffix}")));
            let plain = read("").map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
            files.insert(
                name,
                Asset::new(content_type, plain, read(".br").ok(), read(".gz").ok()),
            );
        }
        Ok(Self { files })
    }

    /// In-memory files, for tests.
    #[cfg(test)]
    pub fn from_files(files: &[(&'static str, &[u8])]) -> Self {
        let files = files
            .iter()
            .map(|&(name, body)| {
                let content_type = FILES
                    .iter()
                    .find(|f| f.0 == name)
                    .map_or("text/plain", |f| f.1);
                (name, Asset::new(content_type, body.to_vec(), None, None))
            })
            .collect();
        Self { files }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.files
            .get(name)
            .and_then(|a| std::str::from_utf8(&a.plain).ok())
    }

    /// The file, precompressed if the browser accepts it, or 304 if the
    /// browser's copy is current. Browsers revalidate on each load (cheap
    /// thanks to the ETag), so a new deploy shows up straight away.
    pub fn serve(&self, name: &str, req: &HeaderMap) -> Option<Response> {
        let asset = self.files.get(name)?;
        let mut res = Response::builder()
            .header(header::ETAG, asset.etag.clone())
            .header(header::CACHE_CONTROL, "no-cache")
            .header(header::VARY, "Accept-Encoding");
        if req.get(header::IF_NONE_MATCH) == Some(&asset.etag) {
            return Some(
                res.status(StatusCode::NOT_MODIFIED)
                    .body(Body::empty())
                    .unwrap(),
            );
        }
        let accepts = |enc: &str| {
            req.get(header::ACCEPT_ENCODING)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| {
                    v.split(',')
                        .any(|e| e.split(';').next().unwrap_or("").trim() == enc)
                })
        };
        let body = match (&asset.br, &asset.gz) {
            (Some(br), _) if accepts("br") => {
                res = res.header(header::CONTENT_ENCODING, "br");
                br
            }
            (_, Some(gz)) if accepts("gzip") => {
                res = res.header(header::CONTENT_ENCODING, "gzip");
                gz
            }
            _ => &asset.plain,
        };
        Some(
            res.header(header::CONTENT_TYPE, asset.content_type)
                .body(Body::from(body.clone()))
                .unwrap(),
        )
    }
}

impl Asset {
    fn new(
        content_type: &'static str,
        plain: Vec<u8>,
        br: Option<Vec<u8>>,
        gz: Option<Vec<u8>>,
    ) -> Self {
        let hash = Sha256::digest(&plain);
        let hex: String = hash[..12].iter().map(|b| format!("{b:02x}")).collect();
        let etag = HeaderValue::from_str(&format!("\"{hex}\"")).expect("hex is a valid header");
        Self {
            content_type,
            plain,
            br,
            gz,
            etag,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> Assets {
        let mut a = Assets::from_files(&[("mq_js_bundle.js", b"plain js")]);
        a.files.get_mut("mq_js_bundle.js").unwrap().br = Some(b"brotli js".to_vec());
        a
    }

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), HeaderValue::from_str(v).unwrap()))
            .collect()
    }

    #[test]
    fn unknown_files_are_not_served() {
        assert!(assets().serve("../Cargo.toml", &HeaderMap::new()).is_none());
        assert!(assets().serve("secret.txt", &HeaderMap::new()).is_none());
    }

    #[test]
    fn picks_brotli_when_accepted() {
        let res = assets()
            .serve(
                "mq_js_bundle.js",
                &headers(&[(header::ACCEPT_ENCODING, "gzip, br")]),
            )
            .unwrap();
        assert_eq!(res.headers()[header::CONTENT_ENCODING], "br");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        let res = assets()
            .serve("mq_js_bundle.js", &HeaderMap::new())
            .unwrap();
        assert!(res.headers().get(header::CONTENT_ENCODING).is_none());
    }

    #[test]
    fn matching_etag_gives_304() {
        let a = assets();
        let etag = a
            .serve("mq_js_bundle.js", &HeaderMap::new())
            .unwrap()
            .headers()[header::ETAG]
            .clone();
        let res = a
            .serve(
                "mq_js_bundle.js",
                &headers(&[(header::IF_NONE_MATCH, etag.to_str().unwrap())]),
            )
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
    }
}
