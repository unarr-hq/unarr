//! The requests and answers of the engine, as `NzbDrone.Common.Http` has
//! them: a request with its own cookies, sent without a shared cookie jar;
//! an answer whose cookies are the request's with the `Set-Cookie`s laid
//! over them (`HttpResponse.GetCookies`).

use std::time::Duration;

/// `HttpMethod`, the two the engine sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
        }
    }
}

/// `HttpRequest`.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    /// Set semantics: a name appears once, the last value kept.
    pub headers: Vec<(String, String)>,
    /// A dictionary: a name appears once; `None` deletes the cookie.
    pub cookies: Vec<(String, Option<String>)>,
    /// The body and its content type.
    pub body: Option<(String, Vec<u8>)>,
    pub allow_auto_redirect: bool,
    pub suppress_http_error: bool,
    /// The definition's encoding, used for the form and the answer.
    pub encoding: &'static encoding_rs::Encoding,
    pub timeout: Option<Duration>,
    /// The hosts of the indexer's site ([`hosts_of`]): the cookies go to
    /// them and their subdomains only, and a redirect elsewhere takes no
    /// credential along (a deliberate difference, DESIGN.md section 25).
    /// None named: everything goes anywhere, as in the original.
    pub site: Vec<String>,
    /// The HTTP or SOCKS indexer proxy the request goes through, by its
    /// address (`HttpProxySettings`); `None` for Settings > General's.
    pub proxy: Option<String>,
}

impl Request {
    /// `new HttpRequestBuilder(url).Build()`: no redirect followed.
    pub fn new(method: Method, url: impl Into<String>) -> Request {
        Request {
            method,
            url: url.into(),
            headers: Vec::new(),
            cookies: Vec::new(),
            body: None,
            allow_auto_redirect: false,
            suppress_http_error: false,
            encoding: encoding_rs::UTF_8,
            timeout: None,
            site: Vec::new(),
            proxy: None,
        }
    }

    /// `Headers.Set`: a null value removes the header.
    pub fn set_header(&mut self, name: &str, value: Option<&str>) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        if let Some(v) = value {
            self.headers.push((name.to_string(), v.to_string()));
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// `Cookies[name] = value`.
    pub fn set_cookie(&mut self, name: &str, value: Option<String>) {
        match self.cookies.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = value,
            None => self.cookies.push((name.to_string(), value)),
        }
    }

    /// `SetCookies(dictionary)`: each one set.
    pub fn set_cookies(&mut self, cookies: &[(String, String)]) {
        for (k, v) in cookies {
            self.set_cookie(k, Some(v.clone()));
        }
    }

    /// The `Cookie` header the request's container gives, none to a host
    /// outside the cookies' site.
    pub fn cookie_header(&self) -> Option<String> {
        if !self.on_site() {
            return None;
        }
        let parts: Vec<String> = self
            .cookies
            .iter()
            .filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={v}")))
            .collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Whether the address is the site's, or no site is named.
    fn on_site(&self) -> bool {
        let host = self.host();
        self.site.is_empty() || self.site.iter().any(|site| within(&host, site))
    }

    /// To an address outside the site, the request says only what it wants
    /// and in which program's name: no other header, no form.
    pub fn keep_to_site(&mut self) {
        const PLAIN: [&str; 3] = ["Accept", "Accept-Language", "User-Agent"];
        if self.on_site() {
            return;
        }
        self.headers
            .retain(|(name, _)| PLAIN.iter().any(|p| name.eq_ignore_ascii_case(p)));
        if self.body.take().is_some() {
            self.method = Method::Get;
        }
    }

    /// The request sent on to where its answer redirects. One that stays on
    /// the host it was sent to is left whole.
    pub fn redirect_to(&mut self, url: String) {
        let from = self.host();
        self.url = url;
        if !within(&self.host(), &from) {
            self.keep_to_site();
        }
    }

    /// `AddFormParameter` for each pair, then `ApplyFormData`: url-encoded
    /// in the definition's encoding (names as they are), or multipart when
    /// a value is longer than 1024 bytes.
    pub fn set_form(&mut self, pairs: &[(String, String)]) {
        if pairs.is_empty() {
            return;
        }
        let encoding = self.encoding;
        if pairs.iter().any(|(_, v)| encoding.encode(v).0.len() > 1024) {
            let boundary = format!(
                "-----------------------------{:014x}",
                chrono::Utc::now().timestamp_micros() * 10
            );
            let mut body = Vec::new();
            for (k, v) in pairs {
                body.extend_from_slice(
                    format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n")
                        .as_bytes(),
                );
                body.extend_from_slice(&encoding.encode(v).0);
                body.extend_from_slice(b"\r\n");
            }
            body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            self.body = Some((format!("multipart/form-data; boundary={boundary}"), body));
            return;
        }
        let text = pairs
            .iter()
            .map(|(k, v)| format!("{k}={}", url_encode(v, encoding)))
            .collect::<Vec<_>>()
            .join("&");
        self.body = Some((
            "application/x-www-form-urlencoded".into(),
            encoding.encode(&text).0.into_owned(),
        ));
    }

    /// The body as text (`GetContent`).
    pub fn content(&self) -> Option<String> {
        self.body
            .as_ref()
            .map(|(_, b)| self.encoding.decode(b).0.into_owned())
    }

    pub fn host(&self) -> String {
        reqwest::Url::parse(&self.url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default()
    }
}

/// `HttpResponse`.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The request as last sent (after redirects, with what a proxy added).
    pub request: Request,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// `GetCookies()`.
    pub cookies: Vec<(String, String)>,
    pub data: Vec<u8>,
    pub elapsed_ms: i64,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("Content-Type")
    }

    /// `Content`: decoded with the request's encoding.
    pub fn content(&self) -> String {
        self.request
            .encoding
            .decode_without_bom_handling(&self.data)
            .0
            .into_owned()
    }

    pub fn has_http_error(&self) -> bool {
        self.status >= 400
    }

    pub fn has_server_error(&self) -> bool {
        self.status >= 500
    }

    pub fn has_redirect(&self) -> bool {
        matches!(self.status, 300 | 301 | 302 | 303 | 307 | 308) || self.header("Refresh").is_some()
    }

    /// `RedirectUrl`: `Location` (or a `Refresh`'s URL) against the
    /// request's URL; empty without one.
    pub fn redirect_url(&self) -> String {
        let target = match self.header("Location") {
            Some(l) => l.to_string(),
            None => match self.header("Refresh") {
                Some(r) => match r.split_once("url=").or_else(|| r.split_once("URL=")) {
                    Some((_, u)) => u.trim().to_string(),
                    None => return String::new(),
                },
                None => return String::new(),
            },
        };
        resolve(&self.request.url, &target).unwrap_or(target)
    }
}

/// Whether `host` is the site's or one of its subdomains; a site's `www.`
/// is the site.
fn within(host: &str, site: &str) -> bool {
    let (host, site) = (host.to_ascii_lowercase(), site.to_ascii_lowercase());
    let site = site.strip_prefix("www.").unwrap_or(&site);
    host.strip_suffix(site)
        .is_some_and(|sub| !site.is_empty() && (sub.is_empty() || sub.ends_with('.')))
}

/// The hosts of some addresses.
pub fn hosts_of<'a>(urls: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    urls.into_iter()
        .filter_map(|u| reqwest::Url::parse(u).ok()?.host_str().map(str::to_string))
        .collect()
}

/// `new Uri(baseUri, path)`.
pub fn resolve(base: &str, path: &str) -> Option<String> {
    let base = reqwest::Url::parse(base).ok()?;
    base.join(path).ok().map(|u| u.to_string())
}

/// The cookies an answer leaves: the request's, then each `Set-Cookie`
/// laid over them (an expired one removed), as the request's container
/// gives them for its URL.
pub fn response_cookies(
    request: &Request,
    set_cookies: &[String],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(String, String)> {
    let mut jar: Vec<(String, String)> = request
        .cookies
        .iter()
        .filter_map(|(k, v)| v.clone().map(|v| (k.clone(), v)))
        .collect();
    let path = reqwest::Url::parse(&request.url)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| "/".into());
    for header in set_cookies {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else {
            continue;
        };
        let (name, value) = (name.trim().to_string(), value.trim().to_string());
        if name.is_empty() {
            continue;
        }
        let mut expired = false;
        let mut visible = true;
        for attr in parts {
            let (k, v) = attr.split_once('=').unwrap_or((attr, ""));
            match k.trim().to_ascii_lowercase().as_str() {
                "max-age" => expired |= v.trim().parse::<i64>().is_ok_and(|s| s <= 0),
                "expires" => {
                    if let Ok(t) = chrono::DateTime::parse_from_rfc2822(v.trim().replace('-', " ").as_str()) {
                        expired |= t < now;
                    }
                }
                "path" => visible &= path.starts_with(v.trim()),
                _ => {}
            }
        }
        jar.retain(|(k, _)| *k != name);
        if !expired && visible {
            jar.push((name, value));
        }
    }
    jar
}

/// `WebUtility.UrlEncodeToBytes` over the text's bytes in an encoding:
/// letters, digits and `-_.!*()` kept, a space as `+`, the rest `%XX`.
pub fn url_encode(text: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let bytes = encoding.encode(text).0;
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes.iter() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'*' | b'(' | b')' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `WebUtility.UrlEncode` (UTF-8), the modifier of search paths.
pub fn web_url_encode(text: &str) -> String {
    url_encode(text, encoding_rs::UTF_8)
}

/// `WebUtility.UrlDecodeToBytes` then the encoding.
pub fn url_decode(text: &str, encoding: &'static encoding_rs::Encoding) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    encoding.decode_without_bom_handling(&out).0.into_owned()
}

/// `GetQueryString(encoding, separator)`: `key=UrlEncode(value)`, keys as
/// they are.
pub fn query_string(
    pairs: &[(String, String)],
    encoding: &'static encoding_rs::Encoding,
    separator: &str,
) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", url_encode(v, encoding)))
        .collect::<Vec<_>>()
        .join(separator)
}

/// A `NameValueCollection`: adding a key twice joins the values with a
/// comma, in the key's first place.
pub fn name_value_add(pairs: &mut Vec<(String, String)>, key: &str, value: &str) {
    match pairs.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => {
            slot.1.push(',');
            slot.1.push_str(value);
        }
        None => pairs.push((key.to_string(), value.to_string())),
    }
}

/// `Encoding.GetEncoding(name)` for a definition's `encoding`.
pub fn encoding_for(name: &str) -> &'static encoding_rs::Encoding {
    encoding_rs::Encoding::for_label(name.trim().as_bytes()).unwrap_or(encoding_rs::UTF_8)
}

/// `CookieUtil.CookieHeaderToDictionary`.
pub fn cookie_header_to_pairs(header: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for part in header.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = match part.split_once('=') {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (part, ""),
        };
        if k.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(n, _)| n == k) {
            Some(slot) => slot.1 = v.to_string(),
            None => out.push((k.to_string(), v.to_string())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_as_webutility() {
        assert_eq!(web_url_encode("The Pitt's (2025)!~"), "The+Pitt%27s+(2025)!%7E");
        assert_eq!(url_decode("a+b%2Fc%zz", encoding_rs::UTF_8), "a b/c%zz");
        assert_eq!(url_encode("è", encoding_for("windows-1252")), "%E8");
    }

    #[test]
    fn the_site_is_its_host_with_or_without_www_and_its_subdomains() {
        for (host, site, is) in [
            ("site.example", "site.example", true),
            ("DL.site.example", "site.example", true),
            ("site.example", "www.site.example", true),
            ("evilsite.example", "site.example", false),
            ("site.example.other", "site.example", false),
            ("example", "site.example", false),
            ("", "", false),
        ] {
            assert_eq!(within(host, site), is, "{host} {site}");
        }
    }

    #[test]
    fn cookies_lay_over_the_request() {
        let mut r = Request::new(Method::Get, "https://x.org/index.php");
        r.set_cookie("a", Some("1".into()));
        r.set_cookie("b", Some("2".into()));
        let got = response_cookies(
            &r,
            &[
                "b=3; path=/".into(),
                "c=4; path=/other".into(),
                "a=; Max-Age=0".into(),
            ],
            chrono::Utc::now(),
        );
        assert_eq!(got, vec![("b".to_string(), "3".to_string())]);
    }
}
