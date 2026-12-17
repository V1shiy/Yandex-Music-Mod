use crate::crypto::base64_decode;
use crate::json::JsonValue;

pub const LOCAL_ORIGIN: &str = "https://music-application.localhost";
pub const ELECTRON_ORIGIN: &str = "music-application://desktop";

#[derive(Debug)]
pub enum IpcMessage {
    Send {
        name: String,
        args: Vec<JsonValue>,
    },
    Invoke {
        id: u64,
        name: String,
    },
    WindowDrag,
    WindowResize {
        dir: String,
    },
    ToggleDevtools,
}

impl IpcMessage {
    pub fn parse(raw: &str) -> Option<Self> {
        let v = JsonValue::parse(raw).ok()?;
        match v.get("kind")?.as_str()? {
            "send" => Some(Self::Send {
                name: v.get("name")?.as_str()?.to_string(),
                args: v
                    .get("args")
                    .and_then(|a| a.as_array())
                    .map(|s| s.to_vec())
                    .unwrap_or_default(),
            }),
            "invoke" => Some(Self::Invoke {
                id: v.get("id")?.as_u64()?,
                name: v.get("name")?.as_str()?.to_string(),
            }),
            "window_drag" => Some(Self::WindowDrag),
            "window_resize" => Some(Self::WindowResize {
                dir: v.get("dir")?.as_str()?.to_string(),
            }),
            "toggle_devtools" => Some(Self::ToggleDevtools),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationAction {
    Allow,
    Deny,
    Redirect(String),
}

pub fn classify_navigation_url(url: &str) -> NavigationAction {
    if let Some(rest) = url.strip_prefix(ELECTRON_ORIGIN) {
        let suffix = if rest.is_empty()
            || rest.starts_with('/')
            || rest.starts_with('?')
            || rest.starts_with('#')
        {
            rest
        } else {
            return NavigationAction::Deny;
        };
        return NavigationAction::Redirect(format!("{LOCAL_ORIGIN}{suffix}"));
    }

    let Some(host) = extract_host(url) else {
        return NavigationAction::Deny;
    };

    if is_auth_host(&host) {
        if let Some(rewritten) = rewrite_outgoing_oauth_origin(url) {
            return NavigationAction::Redirect(rewritten);
        }
        return NavigationAction::Allow;
    }

    if is_safe_hostname(&host) {
        NavigationAction::Allow
    } else {
        NavigationAction::Deny
    }
}

pub fn rewrite_outgoing_oauth_origin(url: &str) -> Option<String> {
    let patterns = [
        (
            "https%253A%252F%252Fmusic-application.localhost",
            "music-application%253A%252F%252Fdesktop",
        ),
        (
            "https%253a%252f%252fmusic-application.localhost",
            "music-application%253A%252F%252Fdesktop",
        ),
        (
            "https%3A%2F%2Fmusic-application.localhost",
            "music-application%3A%2F%2Fdesktop",
        ),
        (
            "https%3a%2f%2fmusic-application.localhost",
            "music-application%3A%2F%2Fdesktop",
        ),
        (LOCAL_ORIGIN, ELECTRON_ORIGIN),
    ];

    let mut current = url.to_string();
    let mut changed = false;
    for (from, to) in patterns {
        if current.contains(from) {
            current = current.replace(from, to);
            changed = true;
        }
    }
    if changed {
        Some(current)
    } else {
        None
    }
}

pub fn extract_host(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://")?.1;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn is_yandex_tld(tld: &str) -> bool {
    matches!(tld, "ru" | "com" | "kz" | "by" | "uz" | "net")
}

pub fn is_auth_host(host: &str) -> bool {
    for prefix in [
        "oauth.yandex.",
        "passport.yandex.",
        "sso.passport.yandex.",
        "id.yandex.",
        "sso.ya.",
    ] {
        if let Some(tld) = host.strip_prefix(prefix) {
            if is_yandex_tld(tld) {
                return true;
            }
        }
    }
    false
}

/// Any `*.yandex.{ru,com,kz,by,uz,net}`, `*.ya.ru` and `*.yastatic.net` (login pages, Passport
/// redirects, static assets and API/CDN hosts), plus the local app origin.
pub fn is_safe_hostname(host: &str) -> bool {
    if host == "music-application.localhost" || host == "desktop" {
        return true;
    }
    if host == "ya.ru" || host.ends_with(".ya.ru") {
        return true;
    }
    if host == "yastatic.net" || host.ends_with(".yastatic.net") {
        return true;
    }
    if let Some(tld) = host.strip_prefix("yandex.") {
        if is_yandex_tld(tld) {
            return true;
        }
    }
    if let Some(pos) = host.rfind(".yandex.") {
        let tld = &host[pos + ".yandex.".len()..];
        if !tld.contains('.') && is_yandex_tld(tld) {
            return true;
        }
    }
    false
}

pub fn should_open_external_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Hosts whose API requests must not carry the desktop device/request identifiers.
pub fn is_api_music_net(url: &str) -> bool {
    url.to_ascii_lowercase()
        .starts_with("https://api.music.yandex.net/")
}

/// Telemetry / ad / Plus-promo endpoints that are answered with an empty `204` instead of
/// being fetched. The Plus endpoints mirror the YandexMusicMod `onBeforeRequest` cancel list.
pub const TELEMETRY_URL_PREFIXES: &[&str] = &[
    "https://yandex.ru/clck/",
    "https://mc.yandex.ru/",
    "https://log.strm.yandex.ru/",
    "https://strm.yandex.ru/ping",
    "https://yandex.ru/ads/",
    "https://yandex.ru/an/",
    "https://api.music.yandex.net/dynamic-pages/trigger/",
    "https://api.music.yandex.net/lyric-views",
    "https://api.acquisition-gwe.plus.yandex.net/",
    "https://api.events.plus.yandex.net/",
    "https://events.plus.yandex.net/",
    "https://plus.yandex.net/",
];

pub fn is_blocked_telemetry_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    TELEMETRY_URL_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

/// Wildcard filters to register with `AddWebResourceRequestedFilter`.
pub fn telemetry_filter_patterns() -> Vec<String> {
    TELEMETRY_URL_PREFIXES
        .iter()
        .map(|prefix| format!("{prefix}*"))
        .collect()
}

/// URL form safe for the debug log: no fragment (OAuth tokens live there) and no query values.
pub fn sanitize_url_for_log(url: &str) -> String {
    let no_hash = url.split('#').next().unwrap_or("");
    let (base, query) = match no_hash.split_once('?') {
        Some((b, q)) => (b, q),
        None => (no_hash, ""),
    };
    if query.is_empty() {
        return base.to_string();
    }
    let names: Vec<&str> = query
        .split('&')
        .filter_map(|kv| kv.split('=').next())
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", names.join("&"))
    }
}

pub fn transform_deeplink(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix("yandexmusic://")?;
    Some(format!("/{}", rest.trim_start_matches('/')))
}

pub fn decode_base64_payload(val: &JsonValue) -> Option<Vec<u8>> {
    let b64 = val.get("__ymBytesBase64")?.as_str()?;
    base64_decode(b64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_outgoing_and_incoming_oauth_urls() {
        let outgoing = "https://passport.yandex.ru/auth?noreturn=1&retpath=https%3A%2F%2Foauth.yandex.ru%2Fauthorize%3Fredirect_uri%3Dhttps%253A%252F%252Fmusic-application.localhost%252Foauth%253Flang%253Dru";
        let res = classify_navigation_url(outgoing);
        match res {
            NavigationAction::Redirect(u) => {
                assert!(u.contains("music-application%253A%252F%252Fdesktop%252Foauth"));
                assert!(!u.contains("music-application.localhost"));
            }
            other => panic!("expected Redirect, got {other:?}"),
        }

        let incoming = "music-application://desktop/oauth?redirectUri=%2F&language=ru#access_token=abc123&state=xyz";
        assert_eq!(
            classify_navigation_url(incoming),
            NavigationAction::Redirect(
                "https://music-application.localhost/oauth?redirectUri=%2F&language=ru#access_token=abc123&state=xyz"
                    .to_string()
            )
        );
    }

    #[test]
    fn enforces_safe_hosts_and_deeplinks() {
        assert_eq!(
            classify_navigation_url("https://music-application.localhost/collection"),
            NavigationAction::Allow
        );
        assert_eq!(
            classify_navigation_url("https://evil.example.com/phish"),
            NavigationAction::Deny
        );
        assert_eq!(
            transform_deeplink("yandexmusic://album/12345"),
            Some("/album/12345".to_string())
        );
        assert_eq!(transform_deeplink("https://music.yandex.ru"), None);
    }

    #[test]
    fn allows_login_redirect_hosts_and_rejects_lookalikes() {
        for allowed in [
            "https://id.yandex.ru/profile",
            "https://passport.ya.ru/auth",
            "https://mdd.yandex.net/check",
            "https://yabs.yandex.kz/x",
            "https://music.yandex.by/",
            "https://yandex.uz/",
            "https://yastatic.net/s3/static.js",
            "https://sso.ya.ru/auth",
            "https://api.music.yandex.com/",
        ] {
            assert_eq!(
                classify_navigation_url(allowed),
                NavigationAction::Allow,
                "expected Allow for {allowed}"
            );
        }
        for denied in [
            "https://evil-yandex.ru/",
            "https://yandex.ru.evil.com/",
            "https://music.yandex.localhost/",
            "https://yandex.cn/",
            "https://ya.ru.evil.com/",
            "https://yastatic.net.evil.com/",
        ] {
            assert_eq!(
                classify_navigation_url(denied),
                NavigationAction::Deny,
                "expected Deny for {denied}"
            );
        }
    }

    #[test]
    fn blocks_telemetry_and_strips_only_api_music_host() {
        assert!(is_blocked_telemetry_url(
            "https://mc.yandex.ru/watch/123?rn=42"
        ));
        assert!(is_blocked_telemetry_url("https://strm.yandex.ru/ping?t=1"));
        assert!(is_blocked_telemetry_url(
            "https://api.music.yandex.net/lyric-views?track=1"
        ));
        assert!(!is_blocked_telemetry_url(
            "https://api.music.yandex.net/lyrics?track=1"
        ));
        assert!(is_api_music_net("https://api.music.yandex.net/queues"));
        assert!(!is_api_music_net("https://api.music.yandex.ru/queues"));
        let patterns = telemetry_filter_patterns();
        assert!(patterns.iter().any(|p| p == "https://mc.yandex.ru/*"));
        assert_eq!(patterns.len(), TELEMETRY_URL_PREFIXES.len());
    }

    #[test]
    fn sanitizes_urls_for_logging() {
        assert_eq!(
            sanitize_url_for_log(
                "https://music-application.localhost/oauth?redirectUri=%2F&language=ru#access_token=SECRET&state=abc"
            ),
            "https://music-application.localhost/oauth?redirectUri&language"
        );
        assert_eq!(
            sanitize_url_for_log("https://passport.yandex.ru/auth?noreturn=1&retpath=secret#frag"),
            "https://passport.yandex.ru/auth?noreturn&retpath"
        );
        assert_eq!(
            sanitize_url_for_log("https://music-application.localhost/"),
            "https://music-application.localhost/"
        );
    }
}
