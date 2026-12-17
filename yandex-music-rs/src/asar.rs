use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::crypto::percent_decode;
use crate::ipc::{ELECTRON_ORIGIN, LOCAL_ORIGIN};
use crate::json::JsonValue;
use crate::win32::FileMapping;

/// Default ASAR location for a per-user YandexMusicMod install on Windows:
/// `%LOCALAPPDATA%\Programs\YandexMusicMod\resources\app.asar`.
pub fn default_asar_path() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let p = PathBuf::from(local)
        .join("Programs")
        .join("YandexMusicMod")
        .join("resources")
        .join("app.asar");
    p.is_file().then_some(p)
}

/// PlusUnlocker script served in place of the mod's `yandexMusicMod/renderer.js`.
/// Every exported HTML page loads that path from `<head>`, so the fetch interceptor is
/// installed before the Next.js bundle issues any API requests (port of the
/// YandexMusicMod 5.113.2 `features/plus-unlocker` feature to this host).
pub const PLUS_UNLOCKER_JS: &str = include_str!("plus_unlocker.js");

/// Placeholder for the HMAC signing key in `plus_unlocker.js`; the real value never lives
/// in the repository, only in the environment (`YM_HMAC_SECRET`).
pub const HMAC_SECRET_PLACEHOLDER: &str = "__YM_HMAC_SECRET__";

/// PlusUnlocker script with the HMAC signing key substituted.
///
/// The key for `get-file-info` request signing comes from the `YM_HMAC_SECRET` environment
/// variable: the runtime environment wins, otherwise the value baked in at build time via
/// `option_env!("YM_HMAC_SECRET")` is used. With no key configured the script is still
/// served and everything except the ad-track `get-file-info` bypass works.
pub fn plus_unlocker_script() -> String {
    let secret = std::env::var("YM_HMAC_SECRET")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| option_env!("YM_HMAC_SECRET").map(|v| v.trim().to_string()))
        .unwrap_or_default();
    PLUS_UNLOCKER_JS.replace(HMAC_SECRET_PLACEHOLDER, &secret)
}

#[derive(Debug, Clone, Copy)]
struct AsarEntry {
    offset: u64,
    size: usize,
}

#[derive(Debug)]
pub struct ResolvedAsset<'a> {
    pub status: u16,
    pub mime: &'static str,
    pub body: Cow<'a, [u8]>,
}

pub struct AsarArchive {
    mapping: FileMapping,
    data_offset: u64,
    entries: HashMap<String, AsarEntry>,
}

impl AsarArchive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path)
            .map_err(|e| format!("Failed to open app.asar at {}: {e}", path.display()))?;

        let mut header_prefix = [0u8; 16];
        file.read_exact(&mut header_prefix)
            .map_err(|e| format!("Failed to read ASAR header prefix: {e}"))?;

        let header_size = u32::from_le_bytes(header_prefix[4..8].try_into().unwrap()) as u64;
        let json_len = u32::from_le_bytes(header_prefix[12..16].try_into().unwrap()) as usize;

        if json_len == 0 || json_len > 64 * 1024 * 1024 {
            return Err(format!("Invalid ASAR header JSON length: {json_len}"));
        }

        let mut json_buf = vec![0u8; json_len];
        file.read_exact(&mut json_buf)
            .map_err(|e| format!("Failed to read ASAR JSON header: {e}"))?;

        let json_str = std::str::from_utf8(&json_buf)
            .map_err(|e| format!("ASAR header is not valid UTF-8: {e}"))?;
        let root = JsonValue::parse(json_str)
            .map_err(|e| format!("Failed to parse ASAR JSON tree: {e}"))?;

        let mut entries = HashMap::with_capacity(4096);
        collect_entries(&root, "", &mut entries);

        let data_offset = 8 + header_size;
        let mapping = FileMapping::open(file)?;

        Ok(Self {
            mapping,
            data_offset,
            entries,
        })
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn get_bytes(&self, rel_path: &str) -> Option<&[u8]> {
        let entry = self.entries.get(rel_path)?;
        let start = usize::try_from(self.data_offset.checked_add(entry.offset)?).ok()?;
        let end = start.checked_add(entry.size)?;
        self.mapping.as_slice().get(start..end)
    }

    pub fn resolve_http_request(&self, uri_path: &str) -> ResolvedAsset<'_> {
        let raw_path = uri_path.split('?').next().unwrap_or("");
        let raw_path = raw_path.split('#').next().unwrap_or("");
        let decoded = percent_decode(raw_path);
        let clean = decoded.trim_start_matches('/');

        if clean.split('/').any(|seg| seg == "..") {
            return ResolvedAsset {
                status: 403,
                mime: "text/plain; charset=utf-8",
                body: Cow::Borrowed(b"Forbidden"),
            };
        }

        // The mod's renderer.js is replaced by the embedded PlusUnlocker port: the HTML pages
        // already load this path from <head>, so the fetch interceptor runs before the app.
        if clean.eq_ignore_ascii_case("yandexMusicMod/renderer.js") {
            return ResolvedAsset {
                status: 200,
                mime: "application/javascript; charset=utf-8",
                body: Cow::Owned(plus_unlocker_script().into_bytes()),
            };
        }
        if clean.eq_ignore_ascii_case("yandexMusicMod/renderer.css") {
            return ResolvedAsset {
                status: 200,
                mime: "text/css; charset=utf-8",
                body: Cow::Borrowed(b""),
            };
        }

        if clean.is_empty() {
            return self.serve_or_fallback("app/index.html", true);
        }

        let ext = Path::new(clean)
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());

        if let Some(ext_str) = ext {
            let direct_key = format!("app/{clean}");
            if let Some(asset) = self.asset_for_key(&direct_key, mime_for_ext(&ext_str)) {
                return asset;
            }
            if ext_str == "html" {
                return self.serve_or_fallback("app/not-found.html", false);
            }
            return ResolvedAsset {
                status: 404,
                mime: "text/plain; charset=utf-8",
                body: Cow::Borrowed(b"Not Found"),
            };
        }

        let html_candidate = format!("app/{clean}.html");
        if let Some(asset) = self.asset_for_key(&html_candidate, "text/html; charset=utf-8") {
            return asset;
        }

        let dir_index = format!("app/{clean}/index.html");
        if let Some(asset) = self.asset_for_key(&dir_index, "text/html; charset=utf-8") {
            return asset;
        }

        self.serve_or_fallback("app/not-found.html", false)
    }

    fn asset_for_key(&self, key: &str, mime: &'static str) -> Option<ResolvedAsset<'_>> {
        let bytes = self.get_bytes(key)?;
        Some(ResolvedAsset {
            status: 200,
            mime,
            body: rewrite_origin_body(key, bytes),
        })
    }

    fn serve_or_fallback(&self, key: &str, is_root: bool) -> ResolvedAsset<'_> {
        if let Some(asset) = self.asset_for_key(key, "text/html; charset=utf-8") {
            return asset;
        }
        if !is_root {
            if let Some(asset) = self.asset_for_key("app/index.html", "text/html; charset=utf-8") {
                return asset;
            }
        }
        ResolvedAsset {
            status: 404,
            mime: "text/plain; charset=utf-8",
            body: Cow::Borrowed(b"Not Found"),
        }
    }
}

/// Static export HTML/RSC payloads bake in the Electron host `music-application://desktop`.
/// On WebView2 the shell origin is `https://music-application.localhost`, so the document
/// (and its RSC flight data) must carry the real http(s) origin instead: UrlInitializer derives
/// `origin`/`href`/`tld` from it, and `split(":")[0]` must yield `https` (not `music-application`).
fn rewrite_origin_body<'a>(key: &str, bytes: &'a [u8]) -> Cow<'a, [u8]> {
    let is_document = key.ends_with(".html") || key.ends_with(".htm") || key.ends_with(".txt");
    if !is_document {
        return Cow::Borrowed(bytes);
    }
    match replace_all(bytes, ELECTRON_ORIGIN.as_bytes(), LOCAL_ORIGIN.as_bytes()) {
        Some(owned) => Cow::Owned(owned),
        None => Cow::Borrowed(bytes),
    }
}

fn replace_all(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Option<Vec<u8>> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let first = haystack
        .windows(needle.len())
        .position(|w| w == needle)?
        .min(haystack.len() - needle.len());
    let mut out = Vec::with_capacity(haystack.len() + replacement.len());
    out.extend_from_slice(&haystack[..first]);
    let mut pos = first;
    loop {
        out.extend_from_slice(replacement);
        pos += needle.len();
        let rest = &haystack[pos..];
        match rest.windows(needle.len()).position(|w| w == needle) {
            Some(found) => {
                out.extend_from_slice(&rest[..found]);
                pos += found;
            }
            None => {
                out.extend_from_slice(rest);
                break;
            }
        }
    }
    Some(out)
}

fn collect_entries(node: &JsonValue, prefix: &str, out: &mut HashMap<String, AsarEntry>) {
    let Some(files) = node.get("files").and_then(|v| v.as_object()) else {
        return;
    };

    for (name, child) in files {
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };

        if child.get("files").is_some() {
            collect_entries(child, &full, out);
        } else if child.get("unpacked").and_then(|v| v.as_bool()) != Some(true) {
            let offset = child.get("offset").and_then(|v| {
                v.as_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .or_else(|| v.as_u64())
            });
            let size = child
                .get("size")
                .and_then(|v| v.as_u64())
                .and_then(|s| usize::try_from(s).ok());
            if let (Some(offset), Some(size)) = (offset, size) {
                out.insert(full, AsarEntry { offset, size });
            }
        }
    }
}

pub fn locate_asar(cli_override: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = cli_override {
        if p.is_file() {
            return Ok(p.to_path_buf());
        }
        return Err(format!("Specified --asar file not found: {}", p.display()));
    }

    if let Ok(env_path) = std::env::var("YM_ASAR_PATH") {
        let p = PathBuf::from(&env_path);
        if p.is_file() {
            return Ok(p);
        }
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            for candidate in [exe_dir.join("resources").join("app.asar"), exe_dir.join("app.asar")] {
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }

    if let Some(default_path) = default_asar_path() {
        return Ok(default_path);
    }

    Err(
        "Could not locate app.asar. Pass --asar <path>, set YM_ASAR_PATH, or place resources/app.asar next to the executable."
            .to_string(),
    )
}

pub fn mime_for_ext(ext: &str) -> &'static str {
    match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "mp4" => "video/mp4",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::Write;

    fn insert_tree(node: &mut JsonValue, parts: &[&str], size: usize, offset: usize) {
        let JsonValue::Object(map) = node else { return };
        let files = map
            .entry("files".to_string())
            .or_insert_with(|| JsonValue::Object(BTreeMap::new()));
        let JsonValue::Object(fmap) = files else { return };
        if parts.len() == 1 {
            let mut leaf = BTreeMap::new();
            leaf.insert("size".to_string(), JsonValue::Number(size as f64));
            leaf.insert("offset".to_string(), JsonValue::Str(offset.to_string()));
            fmap.insert(parts[0].to_string(), JsonValue::Object(leaf));
        } else {
            let child = fmap
                .entry(parts[0].to_string())
                .or_insert_with(|| JsonValue::Object(BTreeMap::new()));
            insert_tree(child, &parts[1..], size, offset);
        }
    }

    fn build_synthetic_asar(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut root = JsonValue::Object(BTreeMap::new());
        let mut payload = Vec::new();
        for (path, data) in files {
            let offset = payload.len();
            payload.extend_from_slice(data);
            let parts: Vec<&str> = path.split('/').collect();
            insert_tree(&mut root, &parts, data.len(), offset);
        }
        let json_bytes = root.to_json_string().into_bytes();
        let json_len = json_bytes.len() as u32;
        let pad = (4 - (json_len % 4)) % 4;
        let header_pickle_payload = 4 + json_len + pad;
        let header_size = 4 + header_pickle_payload;

        let mut out = Vec::new();
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&header_size.to_le_bytes());
        out.extend_from_slice(&header_pickle_payload.to_le_bytes());
        out.extend_from_slice(&json_len.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend(std::iter::repeat(0u8).take(pad as usize));
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn resolves_routes_and_serves_embedded_plus_unlocker() {
        let bytes = build_synthetic_asar(&[
            ("app/index.html", b"<!doctype html>home"),
            ("app/collection.html", b"<!doctype html>collection"),
            ("app/not-found.html", b"<!doctype html>404"),
            ("app/_next/static/chunk.js", b"console.log(1)"),
            ("app/yandexMusicMod/renderer.js", b"MOD_RENDERER_FROM_ASAR"),
        ]);

        let tmp = std::env::temp_dir().join(format!(
            "ym_test_{}.asar",
            crate::crypto::generate_uuid_v4()
        ));
        {
            let mut f = File::create(&tmp).unwrap();
            f.write_all(&bytes).unwrap();
        }

        let archive = AsarArchive::open(&tmp).unwrap();
        assert_eq!(archive.entry_count(), 5);

        assert_eq!(archive.resolve_http_request("/").body.as_ref(), b"<!doctype html>home");
        assert_eq!(
            archive.resolve_http_request("/collection?tab=1").body.as_ref(),
            b"<!doctype html>collection"
        );
        assert_eq!(archive.resolve_http_request("/_next/static/chunk.js").status, 200);
        let unlocker = archive.resolve_http_request("/yandexMusicMod/renderer.js");
        assert_eq!(unlocker.status, 200);
        assert!(unlocker.mime.starts_with("application/javascript"));
        assert!(!unlocker.body.starts_with(b"MOD_RENDERER_FROM_ASAR"));
        let unlocker_src = String::from_utf8_lossy(&unlocker.body);
        assert!(unlocker_src.contains("PlusUnlocker"));
        assert!(unlocker_src.contains("hasPlus = true"));
        assert!(!unlocker_src.contains(HMAC_SECRET_PLACEHOLDER));
        assert_eq!(archive.resolve_http_request("/missing.js").status, 404);
        assert_eq!(archive.resolve_http_request("/unknown").body.as_ref(), b"<!doctype html>404");
        assert_eq!(archive.resolve_http_request("/../../secret").status, 403);

        drop(archive);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn rewrites_electron_origin_in_html_and_rsc_payloads() {
        let bytes = build_synthetic_asar(&[
            (
                "app/index.html",
                b"<!doctype html><script>self.__next_f.push([1,\"{\\\"host\\\":\\\"music-application://desktop\\\"}\"])</script>",
            ),
            (
                "app/oauth.html",
                b"<!doctype html><script>{\"host\":\"music-application://desktop\"}</script>",
            ),
            (
                "app/oauth.txt",
                b"1:T1,\"host\":\"music-application://desktop\",\"backendHostTld\":\"net\"",
            ),
            (
                "app/_next/static/chunk.js",
                b"const host=\"music-application://desktop\";",
            ),
        ]);

        let tmp = std::env::temp_dir().join(format!(
            "ym_test_origin_{}.asar",
            crate::crypto::generate_uuid_v4()
        ));
        {
            let mut f = File::create(&tmp).unwrap();
            f.write_all(&bytes).unwrap();
        }
        let archive = AsarArchive::open(&tmp).unwrap();

        for path in ["/", "/oauth", "/oauth.txt"] {
            let asset = archive.resolve_http_request(path);
            assert_eq!(asset.status, 200, "status for {path}");
            let body = String::from_utf8_lossy(&asset.body).into_owned();
            assert!(
                body.contains("https://music-application.localhost"),
                "{path} must carry the local origin: {body}"
            );
            assert!(
                !body.contains("music-application://desktop"),
                "{path} still contains the Electron origin: {body}"
            );
        }

        // JS bundles are not rewritten.
        let js = archive.resolve_http_request("/_next/static/chunk.js");
        assert_eq!(js.body.as_ref(), b"const host=\"music-application://desktop\";");

        drop(archive);
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn plus_unlocker_script_substitutes_secret_placeholder() {
        let script = plus_unlocker_script();
        assert!(script.contains("PlusUnlocker"));
        assert!(script.contains("hasPlus = true"));
        assert!(!script.contains(HMAC_SECRET_PLACEHOLDER));
    }

    #[test]
    fn replace_all_handles_multiple_occurrences() {
        let input = b"a music-application://desktop b music-application://desktop c";
        let out = replace_all(
            input,
            b"music-application://desktop",
            b"https://music-application.localhost",
        )
        .unwrap();
        assert_eq!(
            out.as_slice(),
            b"a https://music-application.localhost b https://music-application.localhost c"
        );
        assert!(replace_all(b"nothing here", b"needle", b"x").is_none());
    }
}
