use super::*;
use crate::{
    config::{S3Settings, SshConfig},
    s3::{self, Entry, Kind, Location, Storage},
};
use std::collections::BTreeMap;

pub(super) fn definitions() -> Vec<Value> {
    let path = json!({"type":"string","minLength":1,"description":"S3 path. /key for a fixed bucket, /bucket/key otherwise. End folder paths with /."});
    let bucket = json!({"type":"string","minLength":1,"description":"Bucket name. Requires a profile without a fixed bucket."});
    let overwrite = json!({"type":"boolean","default":false});
    let mut tools = vec![
        definition(
            "s3_create_bucket",
            "Create a bucket in the configured region.",
            json!({"bucket":bucket}),
            &["bucket"],
            false,
        ),
        definition(
            "s3_delete_bucket",
            "Delete an empty bucket. Does not empty it.",
            json!({"bucket":bucket}),
            &["bucket"],
            false,
        ),
        definition(
            "s3_create_folder",
            "Create an empty S3 folder marker.",
            json!({"path":path}),
            &["path"],
            false,
        ),
        definition(
            "s3_delete_folder",
            "Delete a non-root folder and all objects below it. Requires recursive=true.",
            json!({"path":path,"recursive":{"type":"boolean","enum":[true]}}),
            &["path", "recursive"],
            false,
        ),
        definition(
            "s3_delete_object",
            "Delete a single S3 object.",
            json!({"path":path}),
            &["path"],
            false,
        ),
        definition(
            "s3_presign",
            "Generate a temporary GET URL for one object. Treat the returned URL as a secret.",
            json!({"path":path,"expires_in":{"type":"integer","minimum":1,"maximum":604800,"default":900}}),
            &["path"],
            false,
        ),
        definition(
            "s3_get_metadata",
            "Read object headers and user metadata.",
            json!({"path":path}),
            &["path"],
            true,
        ),
        definition(
            "s3_set_metadata",
            "Replace all user metadata via self-copy. Pass {} to clear. Copy may reset ACLs. Optional content_type.",
            json!({"path":path,"metadata":{"type":"object","additionalProperties":{"type":"string"}},"content_type":{"type":"string","minLength":1}}),
            &["path", "metadata"],
            false,
        ),
        definition(
            "s3_get_acl",
            "Get object or bucket ACL as XML. Use the bucket root for bucket ACL.",
            json!({"path":path}),
            &["path"],
            true,
        ),
        definition(
            "s3_set_acl",
            "Replace object or bucket ACL with a canned ACL. Public grants expose data.",
            json!({"path":path,"acl":{"type":"string","enum":["private","public-read","public-read-write","authenticated-read","bucket-owner-read","bucket-owner-full-control","log-delivery-write"]}}),
            &["path", "acl"],
            false,
        ),
        definition(
            "s3_get_bucket_policy",
            "Read JSON policy at a bucket root.",
            json!({"path":path}),
            &["path"],
            true,
        ),
        definition(
            "s3_set_bucket_policy",
            "Replace the entire bucket access policy. May grant public access or lock out clients.",
            json!({"path":path,"policy":{"type":"object","additionalProperties":true}}),
            &["path", "policy"],
            false,
        ),
        definition(
            "s3_delete_bucket_policy",
            "Remove the access policy at a bucket root.",
            json!({"path":path}),
            &["path"],
            false,
        ),
    ];
    for (name, description) in [
        (
            "s3_copy",
            "Copy an object or folder to an exact destination. End both paths with / for folders.",
        ),
        (
            "s3_move",
            "Move an object or folder by copying then deleting. End both paths with / for folders. Not atomic.",
        ),
        (
            "s3_rename",
            "Rename an object or folder within its parent. Supply a full destination path. End both paths with / for folders.",
        ),
    ] {
        tools.push(definition(
            name,
            description,
            json!({"path":path,"destination":path,"overwrite":overwrite}),
            &["path", "destination"],
            false,
        ));
    }
    tools
}

pub(super) fn names(settings: &S3Settings) -> Vec<String> {
    let mut names: Vec<_> = [
        "list_directory",
        "read_file",
        "write_file",
        "upload",
        "download",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    names.extend(definitions().into_iter().filter_map(|tool| {
        let name = tool["name"].as_str()?;
        if !settings.bucket.is_empty() && matches!(name, "s3_create_bucket" | "s3_delete_bucket") {
            return None;
        }
        Some(name.to_owned())
    }));
    names
}

fn invalid() -> ToolFailure {
    failure(
        "s3.invalidOperation",
        "Invalid S3 arguments or operation outside the configured bucket",
        &[],
    )
}

fn flag(args: &Value, name: &str) -> Result<bool, ToolFailure> {
    args.get(name)
        .map_or(Ok(false), |v| v.as_bool().ok_or_else(invalid))
}

fn location(settings: &S3Settings, path: &str) -> Result<Location, ToolFailure> {
    let relative = path.strip_prefix('/').unwrap_or(path);
    let (bucket, key) = if settings.bucket.is_empty() {
        relative.split_once('/').unwrap_or((relative, ""))
    } else {
        (settings.bucket.as_str(), relative)
    };
    let components = key.strip_suffix('/').unwrap_or(key);
    if (bucket.is_empty() && !relative.is_empty())
        || (!bucket.is_empty() && !s3::valid_bucket(bucket))
        || (!key.is_empty() && !components.split('/').all(s3::valid_component))
        || key.len() > 1024
    {
        return Err(invalid());
    }
    Ok(Location {
        bucket: bucket.into(),
        prefix: key.into(),
    })
}

fn metadata_fields(args: &Value) -> Result<BTreeMap<String, String>, ToolFailure> {
    let mut result = BTreeMap::new();
    for (name, value) in args["metadata"].as_object().ok_or_else(invalid)? {
        let value = value.as_str().ok_or_else(invalid)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            || !value.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
            || result
                .insert(name.to_ascii_lowercase(), value.to_owned())
                .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(result)
}

pub(super) async fn call(
    profile: &SshConfig,
    settings: &S3Settings,
    name: &str,
    args: &Value,
) -> Result<Value, ToolFailure> {
    let secret = crate::secrets::resolve_password(profile)?
        .ok_or_else(|| failure("s3.missingSecret", "Missing S3 secret", &[]))?;
    let storage = Storage::new(profile, secret)?;
    if matches!(name, "s3_create_bucket" | "s3_delete_bucket") {
        let bucket = string_arg(args, "bucket")?;
        if !settings.bucket.is_empty() || !s3::valid_bucket(bucket) {
            return Err(invalid());
        }
        storage
            .change_bucket(bucket, name == "s3_create_bucket")
            .await?;
        return Ok(json!({"bucket":bucket,"completed":true}));
    }
    let transfer = matches!(name, "upload" | "download");
    let path = string_arg(args, if transfer { "remote_path" } else { "path" })?;
    let source = location(settings, path)?;
    let bucket = source.bucket.as_str();
    let key = source.prefix.as_str();
    let object = !key.is_empty() && !key.ends_with('/');
    let overwrite = flag(args, "overwrite")?;
    if bucket.is_empty() && name != "list_directory" {
        return Err(invalid());
    }
    match name {
        "list_directory" => {
            let offset = number_arg(args, "offset", 0, 0, usize::MAX as u64)? as usize;
            let limit = number_arg(args, "limit", 1000, 1, 1000)? as usize;
            let mut folder = source;
            if object {
                folder.prefix.push('/');
            }
            let entries = storage.list(&folder).await?;
            let end = offset.saturating_add(limit).min(entries.len());
            let page: Vec<_> = entries.iter().skip(offset).take(limit).map(|entry| {
                let kind = match entry.kind {
                    Kind::Bucket => "bucket",
                    Kind::Folder => "folder",
                    Kind::Object => "object",
                };
                json!({"name": entry.name, "kind": kind, "size": entry.size, "modified": entry.modified})
            }).collect();
            return Ok(
                json!({"path": path, "entries": page, "total": entries.len(), "next_offset": (end < entries.len()).then_some(end)}),
            );
        }
        "read_file" if object => {
            let encoding = encoding_arg(args)?;
            let offset = number_arg(args, "offset", 0, 0, u64::MAX - MAX_READ_BYTES)?;
            let limit = number_arg(args, "max_bytes", MAX_READ_BYTES, 1, MAX_READ_BYTES)?;
            let bytes = storage.read_chunk(bucket, key, offset, limit).await?;
            return read_result(path, encoding, offset, limit, bytes);
        }
        "write_file" if object => {
            let bytes = write_bytes(args)?;
            let size = bytes.len();
            storage.put_object(bucket, key, bytes, overwrite).await?;
            return Ok(json!({ "path": path, "bytes_written": size }));
        }
        "s3_create_folder" | "s3_delete_folder" if !key.is_empty() => {
            let prefix = format!("{}/", key.trim_end_matches('/'));
            if name == "s3_create_folder" {
                storage.create_folder(bucket, &prefix).await?;
            } else if flag(args, "recursive")? {
                storage.delete_folder(bucket, &prefix).await?;
            } else {
                return Err(invalid());
            }
        }
        "s3_delete_object" if object => storage.delete_object(bucket, key).await?,
        "s3_copy" | "s3_move" | "s3_rename" if !key.is_empty() => {
            let destination = string_arg(args, "destination")?;
            let to = location(settings, destination)?;
            if to.bucket.is_empty()
                || to.prefix.is_empty()
                || to.prefix.ends_with('/') != key.ends_with('/')
            {
                return Err(invalid());
            }
            if name == "s3_rename" {
                fn parent(key: &str) -> Option<&str> {
                    key.trim_end_matches('/')
                        .rsplit_once('/')
                        .map(|(parent, _)| parent)
                }
                if to.bucket != bucket || parent(&to.prefix) != parent(key) {
                    return Err(invalid());
                }
            }
            let count = storage
                .copy_path(&source, &to, name != "s3_copy", overwrite)
                .await?;
            return Ok(
                json!({"path":path,"destination":destination,"objects":count,"completed":true}),
            );
        }
        "s3_presign" if object => {
            let expires = number_arg(args, "expires_in", 900, 1, 604800)?;
            let url = storage.presign_get(bucket, key, expires)?;
            return Ok(json!({"url":url,"expires_in":expires,"method":"GET"}));
        }
        "s3_get_metadata" if object => return Ok(storage.metadata(bucket, key).await?),
        "s3_set_metadata" if object => {
            let metadata = metadata_fields(args)?;
            let content_type = args
                .get("content_type")
                .map(|_| string_arg(args, "content_type"))
                .transpose()?;
            if content_type.is_some_and(|s| !s.bytes().all(|c| c.is_ascii_graphic() || c == b' ')) {
                return Err(invalid());
            }
            storage
                .set_metadata(&source, metadata, content_type)
                .await?;
        }
        "s3_get_acl" if object || key.is_empty() => {
            return Ok(json!({"acl_xml":storage.get_acl(bucket,key).await?}));
        }
        "s3_set_acl" if object || key.is_empty() => {
            let acl = string_arg(args, "acl")?;
            match acl {
                "private" | "public-read" | "public-read-write" | "authenticated-read" => {}
                "bucket-owner-read" | "bucket-owner-full-control" if object => {}
                "log-delivery-write" if key.is_empty() => {}
                _ => return Err(invalid()),
            }
            storage.set_acl(bucket, key, acl).await?;
        }
        "s3_get_bucket_policy" if key.is_empty() => return Ok(storage.get_policy(bucket).await?),
        "s3_set_bucket_policy" if key.is_empty() && args["policy"].is_object() => {
            storage.change_policy(bucket, Some(&args["policy"])).await?;
        }
        "s3_delete_bucket_policy" if key.is_empty() => storage.change_policy(bucket, None).await?,
        "upload" | "download" if !key.is_empty() => {
            let local = Path::new(string_arg(args, "local_path")?);
            if !local.is_absolute()
                || local
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
            {
                return Err(failure(
                    "mcp.absoluteLocalPathRequired",
                    "An absolute local path without .. is required",
                    &[],
                ));
            }
            reject_local_symlinks(local).await?;
            if name == "upload" {
                let meta = tokio::fs::symlink_metadata(local)
                    .await
                    .map_err(|_| invalid())?;
                if !object && !meta.is_dir() {
                    return Err(invalid());
                }
                storage
                    .upload_to(
                        bucket,
                        key.trim_end_matches('/'),
                        local,
                        overwrite,
                        |_, _| {},
                    )
                    .await?;
            } else {
                let entry = Entry {
                    name: key
                        .trim_end_matches('/')
                        .rsplit('/')
                        .next()
                        .ok_or_else(invalid)?
                        .into(),
                    key: key.into(),
                    kind: if object { Kind::Object } else { Kind::Folder },
                    size: 0,
                    modified: String::new(),
                };
                storage
                    .download_to(&source, &entry, local, overwrite, |_, _| {})
                    .await?;
            }
            return Ok(json!({"remote_path":path,"local_path":local,"completed":true}));
        }
        _ => return Err(invalid()),
    }
    Ok(json!({"path":path,"completed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_bucket_is_the_root_for_both_copy_paths() {
        let mut settings = S3Settings {
            bucket: "fixed".into(),
            region: "us-east-1".into(),
            path_style: true,
        };
        let target = location(&settings, "/other/folder/").ok().unwrap();
        assert_eq!(target.bucket, "fixed");
        assert_eq!(target.prefix, "other/folder/");
        assert!(
            !names(&settings)
                .iter()
                .any(|name| name == "s3_delete_bucket")
        );
        for path in ["/../other", "//", "/folder//", "/folder/./object"] {
            assert!(location(&settings, path).is_err());
        }
        settings.bucket.clear();
        let target = location(&settings, "/other/folder/").ok().unwrap();
        assert_eq!(target.bucket, "other");
        assert_eq!(target.prefix, "folder/");
        assert!(
            names(&settings)
                .iter()
                .any(|name| name == "s3_create_bucket")
        );
    }

    #[test]
    fn require_explicit_flags_and_valid_metadata() {
        for name in ["overwrite", "recursive"] {
            assert!(matches!(flag(&json!({}), name), Ok(false)));
            assert!(flag(&json!({(name): "true"}), name).is_err());
        }
        assert!(metadata_fields(&json!({"metadata":{"bad\nname":"value"}})).is_err());
        assert!(metadata_fields(&json!({"metadata":{"name":"bad\r\nvalue"}})).is_err());
        assert!(metadata_fields(&json!({"metadata":{"Name":"a","name":"b"}})).is_err());
    }
}
