use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

impl Storage {
    pub(super) fn object_put(
        &self,
        bucket: &str,
        key: &str,
        hash: &str,
        overwrite: bool,
    ) -> Result<reqwest::RequestBuilder, String> {
        if overwrite {
            self.signed_request(Method::PUT, bucket, key, &[], hash, Headers::new())
        } else {
            self.request(Method::PUT, bucket, key, &[], hash)
        }
    }

    pub(crate) fn presign_get(
        &self,
        bucket: &str,
        key: &str,
        expires: u64,
    ) -> Result<String, String> {
        let now = Utc::now();
        let date = now.format("%Y%m%d").to_string();
        let timestamp = now.format("%Y%m%dT%H%M%SZ").to_string();
        let scope = format!("{date}/{}/s3/aws4_request", self.settings.region);
        let (url, host) = self.target(
            bucket,
            key,
            &[
                ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
                ("X-Amz-Credential", &format!("{}/{scope}", self.access)),
                ("X-Amz-Date", &timestamp),
                ("X-Amz-Expires", &expires.to_string()),
                ("X-Amz-SignedHeaders", "host"),
            ],
        )?;
        let canonical = format!(
            "GET\n{}\n{}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD",
            url.path(),
            url.query().unwrap_or_default()
        );
        let signature = self.signature(&date, &timestamp, &scope, &canonical);
        Ok(format!("{url}&X-Amz-Signature={signature}"))
    }

    async fn send_action(
        &self,
        method: Method,
        bucket: &str,
        key: &str,
        query: &[(&str, &str)],
        headers: Headers,
        body: Vec<u8>,
    ) -> Result<Response, String> {
        let hash = hex::encode(Sha256::digest(&body));
        let response = self
            .signed_request(method, bucket, key, query, &hash, headers)?
            .header("Content-Length", body.len())
            .body(body)
            .send()
            .await
            .map_err(transport_error)?;
        Self::checked(response).await
    }

    pub(crate) async fn change_bucket(&self, bucket: &str, create: bool) -> Result<(), String> {
        if !self.settings.bucket.is_empty() || !valid_bucket(bucket) {
            return Err("s3.invalidProfile".into());
        }
        let method = if create { Method::PUT } else { Method::DELETE };
        let body = if create && self.settings.region != "us-east-1" {
            format!(r#"<CreateBucketConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><LocationConstraint>{}</LocationConstraint></CreateBucketConfiguration>"#, self.settings.region).into_bytes()
        } else {
            Vec::new()
        };
        self.send_action(method, bucket, "", &[], Headers::new(), body)
            .await?;
        Ok(())
    }

    pub(crate) async fn get_acl(&self, bucket: &str, key: &str) -> Result<String, String> {
        self.empty_request(Method::GET, bucket, key, &[("acl", "")])
            .await?
            .text()
            .await
            .map_err(transport_error)
    }

    pub(crate) async fn set_acl(&self, bucket: &str, key: &str, acl: &str) -> Result<(), String> {
        let headers = Headers::from([("x-amz-acl".into(), acl.into())]);
        self.send_action(Method::PUT, bucket, key, &[("acl", "")], headers, vec![])
            .await?;
        Ok(())
    }

    pub(crate) async fn get_policy(&self, bucket: &str) -> Result<Value, String> {
        self.empty_request(Method::GET, bucket, "", &[("policy", "")])
            .await?
            .json()
            .await
            .map_err(|_| "s3.invalidResponse".into())
    }

    pub(crate) async fn change_policy(
        &self,
        bucket: &str,
        policy: Option<&Value>,
    ) -> Result<(), String> {
        let mut headers = Headers::new();
        let (method, body) = if let Some(policy) = policy {
            let body = policy.to_string().into_bytes();
            // The S3 PutBucketPolicy API requires a Content-MD5 transport checksum.
            headers.insert(
                "content-md5".into(),
                STANDARD.encode(md5::Md5::digest(&body)),
            );
            headers.insert("content-type".into(), "application/json".into());
            (Method::PUT, body)
        } else {
            (Method::DELETE, vec![])
        };
        self.send_action(method, bucket, "", &[("policy", "")], headers, body)
            .await?;
        Ok(())
    }

    async fn head(&self, bucket: &str, key: &str) -> Result<Headers, String> {
        let response = self.empty_request(Method::HEAD, bucket, key, &[]).await?;
        let mut result = Headers::new();
        for (name, value) in response.headers() {
            if name.as_str().starts_with("x-amz-meta-")
                || matches!(
                    name.as_str(),
                    "etag"
                        | "last-modified"
                        | "content-length"
                        | "content-type"
                        | "cache-control"
                        | "content-disposition"
                        | "content-encoding"
                        | "content-language"
                        | "expires"
                        | "x-amz-storage-class"
                        | "x-amz-website-redirect-location"
                )
            {
                result.insert(
                    name.to_string(),
                    value.to_str().map_err(|_| "s3.invalidResponse")?.to_owned(),
                );
            }
        }
        Ok(result)
    }

    pub(crate) async fn metadata(&self, bucket: &str, key: &str) -> Result<Value, String> {
        let mut headers = self.head(bucket, key).await?;
        let mut metadata = Headers::new();
        headers.retain(|name, value| {
            if let Some(field) = name.strip_prefix("x-amz-meta-") {
                metadata.insert(field.into(), value.clone());
                false
            } else {
                true
            }
        });
        Ok(json!({"headers": headers, "metadata": metadata}))
    }

    async fn copy_one(
        &self,
        source: &Location,
        destination: &Location,
        headers: &mut Headers,
    ) -> Result<(), String> {
        headers.insert(
            "x-amz-copy-source".into(),
            format!("/{}/{}", source.bucket, encode(&source.prefix, true)),
        );
        let response = self
            .send_action(
                Method::PUT,
                &destination.bucket,
                &destination.prefix,
                &[],
                std::mem::take(headers),
                vec![],
            )
            .await?;
        // CopyObject can return an embedded error even with HTTP 200.
        let body = response.text().await.map_err(transport_error)?;
        let doc = roxmltree::Document::parse(&body).map_err(|_| "s3.invalidResponse")?;
        let root = doc.root_element();
        if !root.has_tag_name("CopyObjectResult")
            || child_text(root, "ETag").is_none_or(str::is_empty)
        {
            return Err("s3.invalidResponse".into());
        }
        Ok(())
    }

    pub(crate) async fn set_metadata(
        &self,
        object: &Location,
        metadata: Headers,
        content_type: Option<&str>,
    ) -> Result<(), String> {
        let mut headers = self.head(&object.bucket, &object.prefix).await?;
        let etag = headers.remove("etag").ok_or("s3.invalidResponse")?;
        headers.retain(|name, _| {
            !name.starts_with("x-amz-meta-") && name != "content-length" && name != "last-modified"
        });
        for (name, value) in metadata {
            headers.insert(format!("x-amz-meta-{name}"), value);
        }
        if let Some(value) = content_type {
            headers.insert("content-type".into(), value.into());
        }
        headers.insert("x-amz-metadata-directive".into(), "REPLACE".into());
        headers.insert("x-amz-copy-source-if-match".into(), etag.clone());
        headers.insert("if-match".into(), etag);
        self.copy_one(object, object, &mut headers).await
    }

    pub(crate) async fn copy_path(
        &self,
        source: &Location,
        destination: &Location,
        moving: bool,
        overwrite: bool,
    ) -> Result<usize, String> {
        let folder = source.prefix.ends_with('/');
        if source.prefix.is_empty()
            || destination.prefix.is_empty()
            || source == destination
            || (folder
                && source.bucket == destination.bucket
                && (destination.prefix.starts_with(&source.prefix)
                    || source.prefix.starts_with(&destination.prefix)))
        {
            return Err("s3.unsupportedKey".into());
        }
        let keys = if folder {
            let entries = self.list_entries(source, true).await?;
            if entries.is_empty()
                || entries.iter().any(|e| {
                    e.kind != Kind::Object
                        || !e.key.starts_with(&source.prefix)
                        || e.key.split('/').any(|part| matches!(part, "." | ".."))
                })
            {
                return Err("s3.unsupportedKey".into());
            }
            entries.into_iter().map(|e| e.key).collect::<Vec<_>>()
        } else {
            vec![source.prefix.clone()]
        };
        let mut originals = Vec::new();
        for key in &keys {
            let mut headers = Headers::new();
            if !overwrite {
                headers.insert("if-none-match".into(), "*".into());
            }
            if moving {
                let etag = self
                    .head(&source.bucket, key)
                    .await?
                    .remove("etag")
                    .ok_or("s3.invalidResponse")?;
                headers.insert("x-amz-copy-source-if-match".into(), etag.clone());
                originals.push((key, etag));
            }
            let from = Location {
                bucket: source.bucket.clone(),
                prefix: key.clone(),
            };
            let to = Location {
                bucket: destination.bucket.clone(),
                prefix: format!("{}{}", destination.prefix, &key[source.prefix.len()..]),
            };
            self.copy_one(&from, &to, &mut headers).await?;
        }
        // Never delete a newly appeared key or a changed source after copying.
        for (key, etag) in originals {
            self.send_action(
                Method::DELETE,
                &source.bucket,
                key,
                &[],
                Headers::from([("if-match".into(), etag)]),
                vec![],
            )
            .await?;
        }
        Ok(keys.len())
    }
}
