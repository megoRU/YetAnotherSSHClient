//! S3 REST operations for the object browser, authenticated with Signature V4.
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use reqwest::{Client, Method, Response, Url};
use sha2::{Digest, Sha256};
use std::time::Duration;

use crate::config::{S3Settings, SshConfig};

mod operations;
mod transfer;
type Headers = std::collections::BTreeMap<String, String>;
pub use transfer::{UploadItem, download_relative, prepare_upload, validate_download_name};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Location {
    pub bucket: String,
    pub prefix: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bucket,
    Folder,
    Object,
}

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub key: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: String,
}

#[derive(Clone)]
pub struct Storage {
    http: Client,
    endpoint: Url,
    settings: S3Settings,
    access: String,
    secret: String,
}

pub fn valid_endpoint(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| {
        matches!(url.scheme(), "https" | "http")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
    })
}

pub fn valid_bucket(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
        && !matches!(value, "." | "..")
        && !value.starts_with('.')
        && !value.ends_with('.')
}

pub fn valid_component(value: &str) -> bool {
    !value.is_empty() && !matches!(value, "." | "..") && !value.contains(['/', '\0'])
}

fn encode(value: &str, keep_slash: bool) -> String {
    let mut encoded = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && b == b'/')
        {
            encoded.push(char::from(b));
        } else {
            use std::fmt::Write;
            write!(encoded, "%{b:02X}").expect("String");
        }
    }
    encoded
}

fn decode(value: &str) -> Result<String, String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        if first == b'%' {
            let pair = tail.get(..2).ok_or("s3.invalidResponse")?;
            let hex = std::str::from_utf8(pair).map_err(|_| "s3.invalidResponse")?;
            bytes.push(u8::from_str_radix(hex, 16).map_err(|_| "s3.invalidResponse")?);
            rest = &tail[2..];
        } else {
            bytes.push(first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).map_err(|_| "s3.invalidResponse".into())
}

fn sign(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn transport_error(_: reqwest::Error) -> String {
    "s3.networkError".into()
}

fn local_error(_: std::io::Error) -> String {
    "s3.localError".into()
}

fn child_text<'a>(node: roxmltree::Node<'a, '_>, tag: &str) -> Option<&'a str> {
    node.children()
        .find(|child| child.has_tag_name(tag))?
        .text()
}

impl Storage {
    pub fn new(profile: &SshConfig, secret: String) -> Result<Self, String> {
        let settings = profile.s3.clone().ok_or("s3.invalidProfile")?;
        if !valid_endpoint(&profile.host)
            || settings.region.is_empty()
            || !settings
                .region
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || profile.user.is_empty()
            || !profile
                .user
                .bytes()
                .all(|b| b.is_ascii_graphic() && b != b',' && b != b'/')
            || secret.is_empty()
            || (!settings.bucket.is_empty() && !valid_bucket(&settings.bucket))
        {
            return Err("s3.invalidProfile".into());
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(transport_error)?;
        Ok(Self {
            http,
            endpoint: Url::parse(&profile.host).map_err(|_| "s3.invalidProfile")?,
            settings,
            access: profile.user.clone(),
            secret,
        })
    }

    fn request(
        &self,
        method: Method,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
        hash: &str,
    ) -> Result<reqwest::RequestBuilder, String> {
        let mut headers = Headers::new();
        if method == Method::PUT {
            headers.insert("if-none-match".into(), "*".into());
        }
        self.signed_request(method, bucket, key, query, hash, headers)
    }

    fn target(
        &self,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
    ) -> Result<(Url, String), String> {
        if !bucket.is_empty() && !valid_bucket(bucket) {
            return Err("s3.invalidProfile".into());
        }
        // URL parsers normalize dot-segments. Refuse ambiguous paths before
        // signing so an operation can never target a different object.
        if key.split('/').any(|part| matches!(part, "." | "..")) {
            return Err("s3.unsupportedKey".into());
        }
        let mut endpoint = self.endpoint.clone();
        let mut path = String::from("/");
        if !bucket.is_empty() {
            if self.settings.path_style {
                path.push_str(bucket);
                path.push('/');
            } else {
                let host = format!(
                    "{bucket}.{}",
                    endpoint.host_str().ok_or("s3.invalidProfile")?
                );
                endpoint
                    .set_host(Some(&host))
                    .map_err(|_| "s3.invalidProfile")?;
            }
        }
        path.push_str(&encode(key, true));
        let host = endpoint.host_str().ok_or("s3.invalidProfile")?;
        let host = match endpoint.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        let mut pairs: Vec<_> = query
            .iter()
            .map(|(k, v)| (encode(k, false), encode(v, false)))
            .collect();
        pairs.sort_unstable();
        let query = pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        let mut url = format!("{}://{host}{path}", endpoint.scheme());
        if !query.is_empty() {
            url.push('?');
            url.push_str(&query);
        }
        let parsed = Url::parse(&url).map_err(|_| "s3.invalidProfile")?;
        if parsed.path() != path {
            return Err("s3.unsupportedKey".into());
        }
        Ok((parsed, host))
    }

    fn signature(&self, date: &str, timestamp: &str, scope: &str, canonical: &str) -> String {
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical))
        );
        let date_key = sign(format!("AWS4{}", self.secret).as_bytes(), date);
        let region_key = sign(&date_key, &self.settings.region);
        let service_key = sign(&region_key, "s3");
        let signing_key = sign(&service_key, "aws4_request");
        hex::encode(sign(&signing_key, &to_sign))
    }

    fn signed_request(
        &self,
        method: Method,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
        hash: &str,
        mut headers: Headers,
    ) -> Result<reqwest::RequestBuilder, String> {
        let (url, host) = self.target(bucket, key, query)?;
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.settings.region);
        headers.insert("host".into(), host);
        headers.insert("x-amz-content-sha256".into(), hash.into());
        headers.insert("x-amz-date".into(), timestamp.clone());
        let signed_headers = headers.keys().cloned().collect::<Vec<_>>().join(";");
        let mut canonical_headers = String::new();
        for (name, value) in &headers {
            let normalized = value.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            canonical_headers.push_str(&format!("{name}:{normalized}\n"));
        }
        let canonical = format!(
            "{method}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{hash}",
            url.path(),
            url.query().unwrap_or_default()
        );
        let signature = self.signature(&date, &timestamp, &scope, &canonical);
        let auth = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access
        );
        let mut request = self.http.request(method, url);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        Ok(request.header("Authorization", auth))
    }

    async fn checked(response: Response) -> Result<Response, String> {
        if response.status().is_success() {
            return Ok(response);
        }
        if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
            return Err("s3.objectExists".into());
        }
        let status = response.status().as_u16().to_string();
        let body = response.text().await.unwrap_or_default();
        let code = roxmltree::Document::parse(&body)
            .ok()
            .and_then(|doc| child_text(doc.root_element(), "Code").map(str::to_owned))
            .filter(|code| code.len() <= 80 && code.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or_default();
        Err(crate::i18n::t(
            "s3.httpError",
            &[("status", &status), ("code", &code)],
        ))
    }

    async fn empty_request(
        &self,
        method: Method,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
    ) -> Result<Response, String> {
        let hash = hex::encode(Sha256::digest([]));
        let response = self
            .request(method, bucket, key, query, &hash)?
            .send()
            .await
            .map_err(transport_error)?;
        Self::checked(response).await
    }

    pub(crate) async fn read_chunk(
        &self,
        bucket: &str,
        key: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<u8>, String> {
        let hash = hex::encode(Sha256::digest([]));
        let request = self.request(Method::GET, bucket, key, &[], &hash)?;
        // A range starting at zero can return 416 for an empty object.
        let request = if offset == 0 {
            request
        } else {
            request.header("Range", format!("bytes={offset}-{}", offset + limit))
        };
        let response = request.send().await.map_err(transport_error)?;
        if response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
            && response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                == Some(format!("bytes */{offset}").as_str())
        {
            return Ok(Vec::new());
        }
        let mut response = Self::checked(response).await?;
        if offset != 0 && response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            return Err("s3.invalidResponse".into());
        }
        let mut bytes = Vec::new();
        let capacity = limit as usize + 1;
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
            bytes.extend_from_slice(&chunk[..chunk.len().min(capacity - bytes.len())]);
            if bytes.len() == capacity {
                break;
            }
        }
        Ok(bytes)
    }

    pub(crate) async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        bytes: Vec<u8>,
        overwrite: bool,
    ) -> Result<(), String> {
        let hash = hex::encode(Sha256::digest(&bytes));
        let response = self
            .object_put(bucket, key, &hash, overwrite)?
            .body(bytes)
            .send()
            .await
            .map_err(transport_error)?;
        Self::checked(response).await?;
        Ok(())
    }

    pub async fn list(&self, location: &Location) -> Result<Vec<Entry>, String> {
        self.list_entries(location, false).await
    }

    async fn list_entries(
        &self,
        location: &Location,
        recursive: bool,
    ) -> Result<Vec<Entry>, String> {
        let mut entries = Vec::new();
        let mut token = String::new();
        let mut seen_tokens = std::collections::BTreeSet::new();
        loop {
            let mut query = Vec::new();
            if !location.bucket.is_empty() {
                query.extend([
                    ("list-type", "2"),
                    ("encoding-type", "url"),
                    ("prefix", location.prefix.as_str()),
                ]);
                if !recursive {
                    query.push(("delimiter", "/"));
                }
            }
            if !token.is_empty() {
                query.push(("continuation-token", token.as_str()));
            }
            let body = self
                .empty_request(Method::GET, &location.bucket, "", &query)
                .await?
                .text()
                .await
                .map_err(transport_error)?;
            let doc = roxmltree::Document::parse(&body).map_err(|_| "s3.invalidResponse")?;
            let root = doc.root_element();
            let next;
            if location.bucket.is_empty() {
                if !root.has_tag_name("ListAllMyBucketsResult") {
                    return Err("s3.invalidResponse".into());
                }
                for node in root.descendants().filter(|n| n.has_tag_name("Bucket")) {
                    if let Some(name) = child_text(node, "Name") {
                        entries.push(Entry {
                            name: name.into(),
                            key: name.into(),
                            kind: Kind::Bucket,
                            size: 0,
                            modified: child_text(node, "CreationDate").unwrap_or_default().into(),
                        });
                    }
                }
                next = child_text(root, "ContinuationToken");
            } else {
                if !root.has_tag_name("ListBucketResult") {
                    return Err("s3.invalidResponse".into());
                }
                let encoded = child_text(root, "EncodingType") == Some("url");
                let decode_key = |key: &str| {
                    if encoded {
                        decode(key)
                    } else {
                        Ok(key.to_owned())
                    }
                };
                for node in root.children() {
                    let (key, kind) = if node.has_tag_name("CommonPrefixes") {
                        (child_text(node, "Prefix"), Kind::Folder)
                    } else if node.has_tag_name("Contents") {
                        (child_text(node, "Key"), Kind::Object)
                    } else {
                        continue;
                    };
                    let key = decode_key(key.ok_or("s3.invalidResponse")?)?;
                    let name = key
                        .strip_prefix(&location.prefix)
                        .ok_or("s3.invalidResponse")?;
                    // The marker for the prefix itself is hidden.
                    if name.is_empty() && !recursive {
                        continue;
                    }
                    let name = if kind == Kind::Folder {
                        name.strip_suffix('/').unwrap_or(name)
                    } else {
                        name
                    };
                    entries.push(Entry {
                        name: name.into(),
                        key,
                        kind,
                        size: child_text(node, "Size")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or_default(),
                        modified: child_text(node, "LastModified").unwrap_or_default().into(),
                    });
                }
                next = child_text(root, "NextContinuationToken");
                if child_text(root, "IsTruncated") == Some("true") && next.is_none_or(str::is_empty)
                {
                    return Err("s3.invalidResponse".into());
                }
            }
            let Some(next) = next.filter(|next| !next.is_empty()) else {
                break;
            };
            if !seen_tokens.insert(next.to_owned()) {
                return Err("s3.invalidResponse".into());
            }
            token = next.to_owned();
        }
        entries.sort_by(|a, b| {
            (a.kind == Kind::Object)
                .cmp(&(b.kind == Kind::Object))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    pub async fn create_folder(&self, bucket: &str, key: &str) -> Result<(), String> {
        let hash = hex::encode(Sha256::digest([]));
        let response = self
            .request(Method::PUT, bucket, key, &[], &hash)?
            .header("Content-Length", 0)
            .send()
            .await
            .map_err(transport_error)?;
        Self::checked(response).await?;
        Ok(())
    }

    pub async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), String> {
        self.empty_request(Method::DELETE, bucket, key, &[]).await?;
        Ok(())
    }

    pub async fn delete_folder(&self, bucket: &str, prefix: &str) -> Result<(), String> {
        if bucket.is_empty() || prefix.is_empty() || !prefix.ends_with('/') {
            return Err("s3.invalidProfile".into());
        }
        let location = Location {
            bucket: bucket.into(),
            prefix: prefix.into(),
        };
        let entries = self.list_entries(&location, true).await?;
        // Validate every key before removing any objects. The prefix marker
        // itself is included, along with all objects currently under it.
        if entries.iter().any(|entry| {
            entry.kind != Kind::Object
                || !entry.key.starts_with(prefix)
                || entry.key.split('/').any(|part| matches!(part, "." | ".."))
        }) {
            return Err("s3.unsupportedKey".into());
        }
        for entry in entries {
            self.delete_object(bucket, &entry.key).await?;
        }
        Ok(())
    }
}
