//! A bounded HTTP endpoint behind nginx. It serializes conditional writes from every browser.
//! Nothing here panics on a hostile request: a bad path is 400, a symlink is 409, a stale
//! `If-Match` is 412, and the process keeps serving.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use solidcraft_web_folder::{MAX_LIST_BYTES, MAX_LISTING, from_endpoint, valid};

const MAX_BYTES: u64 = 256 * 1024 * 1024;
const MARKER: &str = "X-SolidCraft-Folder";

type Reply = (u16, String, Vec<u8>);

fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(io::Error::other("not a regular design file within the size limit"));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("file is too large"));
    }
    Ok(bytes)
}

fn etag(bytes: &[u8]) -> String {
    format!("\"{:x}\"", Sha256::digest(bytes))
}

/// Reject a symlink at every component. A missing component is allowed: a save creates the file.
fn resolve(root: &Path, name: &str) -> io::Result<PathBuf> {
    let mut path = root.to_path_buf();
    for part in name.split('/').filter(|part| !part.is_empty()) {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(io::Error::other("symlinks are not served")),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(path)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
}

/// One `create_dir` per missing ancestor, default mode, so a new folder inherits the parent's
/// default ACL. Each existing or created component is checked again: a symlink or a file stops
/// the request and nothing past it is created.
fn ensure_parents(root: &Path, name: &str) -> io::Result<()> {
    let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let mut built = String::new();
    for part in &parts[..parts.len() - 1] {
        if !built.is_empty() {
            built.push('/');
        }
        built.push_str(part);
        let path = resolve(root, &built)?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(io::Error::other("symlinks are not served")),
            Ok(meta) if meta.file_type().is_dir() => continue,
            Ok(_) => return Err(io::Error::other("not a directory")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let path = resolve(root, &built)?;
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other("symlinks are not served"));
        }
        if !meta.file_type().is_dir() {
            return Err(io::Error::other("not a directory"));
        }
    }
    Ok(())
}

fn empty(code: u16) -> io::Result<Reply> {
    Ok((code, String::new(), Vec::new()))
}

fn listing(path: &Path) -> io::Result<Reply> {
    let mut entries = Vec::new();
    for (index, entry) in fs::read_dir(path)?.take(MAX_LISTING + 1).enumerate() {
        if index >= MAX_LISTING {
            return empty(413);
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let kind = entry.file_type()?;
        if !valid(&name) || name.contains('/') || (!kind.is_dir() && !kind.is_file()) {
            continue;
        }
        let mut item = serde_json::Map::new();
        item.insert("name".to_string(), serde_json::Value::String(name));
        item.insert("directory".to_string(), serde_json::Value::Bool(kind.is_dir()));
        entries.push(serde_json::Value::Object(item));
    }
    entries.sort_by(|a, b| a.get("name").and_then(serde_json::Value::as_str).cmp(&b.get("name").and_then(serde_json::Value::as_str)));
    let bytes = serde_json::to_vec(&entries).map_err(|error| io::Error::other(error.to_string()))?;
    if bytes.len() > MAX_LIST_BYTES {
        return empty(413);
    }
    Ok((200, String::new(), bytes))
}

fn handle(root: &Path, method: &str, uri: &str, headers: &[(String, String)], body: &[u8]) -> io::Result<Reply> {
    let uri = uri.strip_suffix('/').unwrap_or(uri);
    let name = if uri == "/designs" {
        String::new()
    } else {
        let Some(name) = from_endpoint(uri) else { return empty(400) };
        name
    };
    let path = resolve(root, &name)?;
    let header = |key: &str| headers.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str());
    match method {
        "OPTIONS" => empty(204),
        "GET" | "HEAD" if is_real_dir(&path) => listing(&path),
        "GET" | "HEAD" => {
            let bytes = read_file(&path)?;
            Ok((200, etag(&bytes), bytes))
        }
        "PUT" if !name.is_empty() && !is_real_dir(&path) => {
            let previous = match read_file(&path) {
                Ok(bytes) => Some(etag(&bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            let stale = header("if-match").is_some_and(|value| previous.as_deref() != Some(value));
            let exists = header("if-none-match") == Some("*") && previous.is_some();
            if stale || exists {
                return empty(412);
            }
            ensure_parents(root, &name)?;
            // A sibling temporary file keeps the replacement atomic, including on a NAS mount.
            let temp = path.with_file_name(format!(
                ".solidcraft-write-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
            ));
            let result = (|| {
                let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
                file.write_all(body)?;
                file.sync_all()?;
                fs::rename(&temp, &path)
            })();
            let _ = fs::remove_file(&temp);
            result?;
            Ok((if previous.is_some() { 204 } else { 201 }, etag(body), Vec::new()))
        }
        "MKCOL" if !name.is_empty() => {
            ensure_parents(root, &name)?;
            // The final folder is still a single create: an existing directory or file is an error.
            fs::create_dir(&path)?;
            empty(201)
        }
        "DELETE" if !name.is_empty() => {
            if is_real_dir(&path) {
                fs::remove_dir(&path)?
            } else {
                fs::remove_file(&path)?
            }
            empty(204)
        }
        _ => empty(405),
    }
}

fn status_of(result: io::Result<Reply>) -> Reply {
    match result {
        Ok(reply) => reply,
        Err(error) => {
            let code = match error.kind() {
                io::ErrorKind::NotFound => 404,
                io::ErrorKind::PermissionDenied => 403,
                _ => 409,
            };
            (code, String::new(), Vec::new())
        }
    }
}

fn serve(root: &Path, stream: &mut TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.by_ref().take(8192).read_line(&mut line)?;
    let mut request = line.split_whitespace();
    let method = request.next().unwrap_or("").to_string();
    let uri = request.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut total = line.len();
    loop {
        line.clear();
        let read = reader.by_ref().take(8192).read_line(&mut line)?;
        total += read;
        if total > 32_768 || read == 0 {
            return Err(io::Error::other("invalid headers"));
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let (key, value) = line.split_once(':').ok_or_else(|| io::Error::other("invalid header"))?;
        headers.push((key.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    let length = match headers.iter().find(|(key, _)| key == "content-length") {
        Some((_, value)) => value.parse::<u64>().map_err(|_| io::Error::other("invalid content length"))?,
        None => 0,
    };
    let result = if length > MAX_BYTES {
        empty(413)
    } else {
        let mut body = vec![0; length as usize];
        if length > 0 {
            reader.read_exact(&mut body)?;
        }
        handle(root, &method, &uri, &headers, &body)
    };
    let (status, tag, bytes) = status_of(result);
    write!(
        stream,
        "HTTP/1.1 {status} Response\r\nConnection: close\r\nCache-Control: no-store\r\n{MARKER}: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        bytes.len()
    )?;
    if !tag.is_empty() {
        write!(stream, "ETag: {tag}\r\n")?;
    }
    write!(stream, "\r\n")?;
    if method != "HEAD" {
        stream.write_all(&bytes)?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let root = fs::canonicalize("/designs")?;
    if !root.is_dir() {
        return Err(io::Error::other("/designs must be a directory"));
    }
    let listener = TcpListener::bind("127.0.0.1:8081")?;
    for stream in listener.incoming() {
        match stream {
            Ok(mut stream) => {
                if let Err(error) = serve(&root, &mut stream) {
                    let _ = writeln!(io::stderr(), "folder request: {error}");
                }
            }
            Err(error) => {
                let _ = writeln!(io::stderr(), "folder connection: {error}");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "solidcraft-folder-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn call(root: &Path, method: &str, uri: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
        let headers = headers.iter().map(|(key, value)| (key.to_ascii_lowercase(), (*value).to_string())).collect::<Vec<_>>();
        status_of(handle(root, method, uri, &headers, body))
    }

    #[test]
    fn put_get_listing_and_conditional_writes() {
        let root = root();
        assert_eq!(call(&root, "OPTIONS", "/designs/", &[], b"").0, 204);
        assert_eq!(call(&root, "MKCOL", "/designs/Parts/", &[], b"").0, 201);
        let (created, tag, _) = call(&root, "PUT", "/designs/Parts/test.sc", &[("If-None-Match", "*")], b"first design");
        assert_eq!(created, 201);
        assert!(!tag.is_empty());
        let (status, read_tag, bytes) = call(&root, "GET", "/designs/Parts/test.sc", &[], b"");
        assert_eq!(status, 200);
        assert_eq!(bytes, b"first design");
        assert_eq!(read_tag, tag);
        let (listed, _, listing) = call(&root, "GET", "/designs/Parts/", &[], b"");
        assert_eq!(listed, 200);
        let text = String::from_utf8(listing).unwrap();
        assert!(text.contains("test.sc"), "{text}");
        assert!(!text.contains("solidcraft-write"), "{text}");
        let (updated, new_tag, _) = call(&root, "PUT", "/designs/Parts/test.sc", &[("If-Match", &tag)], b"other design");
        assert_eq!(updated, 204);
        assert_ne!(new_tag, tag);
        let (stale, _, _) = call(&root, "PUT", "/designs/Parts/test.sc", &[("If-Match", &tag)], b"stale design");
        assert_eq!(stale, 412);
        assert_eq!(call(&root, "GET", "/designs/Parts/test.sc", &[], b"").2, b"other design");
        assert_eq!(call(&root, "PUT", "/designs/Parts/test.sc", &[("If-None-Match", "*")], b"duplicate").0, 412);
        assert_eq!(fs::read(root.join("Parts/test.sc")).unwrap(), b"other design");
        assert_eq!(call(&root, "DELETE", "/designs/Parts/test.sc", &[], b"").0, 204);
        assert_eq!(call(&root, "GET", "/designs/Parts/test.sc", &[], b"").0, 404);
        assert_eq!(call(&root, "DELETE", "/designs/Parts/", &[], b"").0, 204);
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn traversal_is_400_and_symlinks_are_not_served() {
        let root = root();
        for uri in ["/designs/%2e%2e/x", "/designs/%252e%252e/x", "/designs/a%2Fx", "/designs/a%5Cx", "/designs/%2E%2E/x", "/designs/a%00b"] {
            assert_eq!(call(&root, "GET", uri, &[], b"").0, 400, "{uri}");
            assert_eq!(call(&root, "PUT", uri, &[], b"nope").0, 400, "{uri}");
        }
        fs::write(root.join("kept.sc"), b"kept").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("kept.sc", root.join("link.sc")).unwrap();
            std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
            assert_eq!(call(&root, "GET", "/designs/link.sc", &[], b"").0, 409);
            assert_eq!(call(&root, "PUT", "/designs/link.sc", &[], b"replaced").0, 409);
            assert_eq!(call(&root, "GET", "/designs/loop/kept.sc", &[], b"").0, 409);
            assert_eq!(fs::read(root.join("kept.sc")).unwrap(), b"kept");
        }
        let listed = String::from_utf8(call(&root, "GET", "/designs/", &[], b"").2).unwrap();
        assert!(listed.contains("kept.sc"), "{listed}");
        assert!(!listed.contains("link.sc"), "{listed}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_put_and_mkcol_create_missing_parents() {
        let root = root();
        let (created, _, _) = call(&root, "PUT", "/designs/Deep/er/test.sc", &[], b"nested");
        assert_eq!(created, 201);
        assert_eq!(fs::read(root.join("Deep/er/test.sc")).unwrap(), b"nested");
        assert!(fs::symlink_metadata(root.join("Deep")).unwrap().file_type().is_dir());
        assert!(fs::symlink_metadata(root.join("Deep/er")).unwrap().file_type().is_dir());
        assert_eq!(call(&root, "GET", "/designs/Deep/er/test.sc", &[], b"").2, b"nested");
        let listed = String::from_utf8(call(&root, "GET", "/designs/Deep/er/", &[], b"").2).unwrap();
        assert!(listed.contains("test.sc"), "{listed}");
        let parent = String::from_utf8(call(&root, "GET", "/designs/Deep/", &[], b"").2).unwrap();
        assert!(parent.contains("\"er\""), "{parent}");

        assert_eq!(call(&root, "MKCOL", "/designs/a/b/c", &[], b"").0, 201);
        assert!(root.join("a/b/c").is_dir());
        assert_eq!(call(&root, "MKCOL", "/designs/a/b/c", &[], b"").0, 409);
        fs::write(root.join("a/b/file"), b"x").unwrap();
        assert_eq!(call(&root, "MKCOL", "/designs/a/b/file", &[], b"").0, 409);
        assert_eq!(fs::read(root.join("a/b/file")).unwrap(), b"x");

        for uri in ["/designs/../outside.sc", "/designs/Deep/../../outside.sc", "/designs/%2e%2e/x", "/designs/a%2Fx"] {
            assert_eq!(call(&root, "PUT", uri, &[], b"nope").0, 400, "{uri}");
            assert_eq!(call(&root, "MKCOL", uri, &[], b"").0, 400, "{uri}");
        }
        assert!(!root.join("outside.sc").exists());

        #[cfg(unix)]
        {
            let external = std::env::temp_dir().join(format!(
                "solidcraft-folder-out-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
            ));
            fs::create_dir(&external).unwrap();
            std::os::unix::fs::symlink(&external, root.join("linked")).unwrap();
            assert_eq!(call(&root, "PUT", "/designs/linked/nested/x.sc", &[], b"escape").0, 409);
            assert_eq!(call(&root, "MKCOL", "/designs/linked/made", &[], b"").0, 409);
            assert!(!external.join("nested").exists());
            assert!(!external.join("x.sc").exists());
            assert!(!external.join("made").exists());
            let _ = fs::remove_dir_all(&external);
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_request_carries_the_marker_and_a_strong_etag() {
        let root = root();
        let response = exchange(&root, "PUT /designs/a.sc HTTP/1.1\r\nHost: folder\r\nContent-Length: 4\r\nIf-None-Match: *\r\n\r\npart");
        assert!(response.starts_with("HTTP/1.1 201 "), "{response}");
        assert!(response.to_ascii_lowercase().contains("x-solidcraft-folder: 1"), "{response}");
        let tag = header(&response, "etag");
        assert!(tag.starts_with('"') && tag.ends_with('"') && tag.len() > 2, "{tag}");
        let get = exchange(&root, "GET /designs/a.sc HTTP/1.1\r\nHost: folder\r\n\r\n");
        assert!(get.contains("\r\n\r\npart"), "{get}");
        assert_eq!(header(&get, "etag"), tag);
        let head = exchange(&root, "HEAD /designs/a.sc HTTP/1.1\r\nHost: folder\r\n\r\n");
        assert!(!head.contains("part"), "{head}");
        assert_eq!(header(&head, "etag"), tag);
        let too_big = format!("PUT /designs/a.sc HTTP/1.1\r\nHost: folder\r\nContent-Length: {}\r\n\r\n", MAX_BYTES + 1);
        let rejected = exchange(&root, &too_big);
        assert!(rejected.starts_with("HTTP/1.1 413 "), "{rejected}");
        assert_eq!(fs::read(root.join("a.sc")).unwrap(), b"part");
        let _ = fs::remove_dir_all(&root);
    }

    fn header(response: &str, name: &str) -> String {
        response
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case(name).then(|| value.trim().to_string())
            })
            .unwrap_or_default()
    }

    fn exchange(root: &Path, request: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let root = root.to_path_buf();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            serve(&root, &mut stream).unwrap();
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let mut bytes = Vec::new();
        let _ = client.read_to_end(&mut bytes);
        server.join().unwrap();
        String::from_utf8(bytes).unwrap()
    }
}
