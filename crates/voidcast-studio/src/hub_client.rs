//! Optional Studio client. Requests only run on explicit user actions, off the render thread.
use crate::community::{Look, MAX_LOOK_BYTES};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::io::Read;
use std::time::Duration;
use zed_reqwest::{blocking::Client, redirect::Policy, StatusCode, Url};

const MAX_FEED_BYTES: u64 = 128 * 1024;
pub(crate) const MAX_FEED_ITEMS: usize = 48;

#[derive(Clone)]
pub struct Hub {
    endpoint: Url,
    token: Option<String>,
    local_ip: Option<std::net::IpAddr>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Address,
    Unavailable,
    Auth,
    Duplicate,
    Rejected,
    InvalidResponse,
    TooLarge,
}

impl Problem {
    pub fn message(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Address, false) => "请检查 VOIDCAST_HUB_URL。远程地址需要 HTTPS。",
            (Self::Address, true) => "Check VOIDCAST_HUB_URL. Remote hosts require HTTPS.",
            (Self::Unavailable, false) => "无法连接分享服务，请确认 Hub 已启动。本地场景仍可使用。",
            (Self::Unavailable, true) => "Hub unavailable. Check the server or use your offline library.",
            (Self::Auth, false) => "访问被拒绝，请检查 VOIDCAST_HUB_TOKEN。",
            (Self::Auth, true) => "Access denied. Check VOIDCAST_HUB_TOKEN.",
            (Self::Duplicate, false) => "该场景已在社区中。",
            (Self::Duplicate, true) => "This Look is already on the Hub.",
            (Self::Rejected, false) => "分享服务拒绝了请求，请检查配置后重试。",
            (Self::Rejected, true) => "Request rejected. Check the Hub configuration and retry.",
            (Self::TooLarge, false) => "社区返回的内容过大。",
            (Self::TooLarge, true) => "The Hub response was too large.",
            (Self::InvalidResponse, false) => "场景格式不兼容，保留上次的列表。",
            (Self::InvalidResponse, true) => "Incompatible response. Kept the previous list.",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed<'a> {
    #[serde(borrow)]
    looks: Vec<&'a RawValue>,
}

fn decode_feed(bytes: &[u8]) -> Result<Vec<Look>, Problem> {
    if bytes.len() as u64 > MAX_FEED_BYTES {
        return Err(Problem::TooLarge);
    }
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(Problem::InvalidResponse);
    }
    let feed: Feed = serde_json::from_slice(bytes).map_err(|_| Problem::InvalidResponse)?;
    if feed.looks.len() > MAX_FEED_ITEMS {
        return Err(Problem::TooLarge);
    }
    let mut looks = Vec::with_capacity(feed.looks.len());
    for raw in feed.looks {
        let item = Look::from_json(raw.get().as_bytes()).map_err(|_| Problem::InvalidResponse)?;
        if looks.contains(&item) {
            return Err(Problem::InvalidResponse);
        }
        looks.push(item);
    }
    Ok(looks)
}

impl Hub {
    pub fn configured() -> Result<Self, Problem> {
        let base = std::env::var("VOIDCAST_HUB_URL").unwrap_or_else(|_| "http://127.0.0.1:47831".into());
        let token = std::env::var("VOIDCAST_HUB_TOKEN").ok().filter(|t| !t.is_empty());
        Self::new(&base, token)
    }

    fn new(base: &str, token: Option<String>) -> Result<Self, Problem> {
        let mut url = Url::parse(base).map_err(|_| Problem::Address)?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if !(url.scheme() == "https" || (url.scheme() == "http" && local))
            || url.host_str().is_none() || url.password().is_some() || !url.username().is_empty()
            || url.query().is_some() || url.fragment().is_some() || url.path() != "/"
        {
            return Err(Problem::Address);
        }
        url.set_path("/v1/looks");
        Ok(Self { endpoint: url, token, local_ip: None })
    }

    pub fn via(mut self, ip: std::net::Ipv4Addr) -> Self {
        // A local Hub is always reached via loopback, including on RNDIS-only rigs.
        if !ip.is_unspecified() && !matches!(self.endpoint.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")) {
            self.local_ip = Some(ip.into());
        }
        self
    }

    pub fn origin(&self) -> String {
        self.endpoint.origin().ascii_serialization()
    }

    fn request(&self, publish: Option<&Look>) -> Result<Vec<u8>, Problem> {
        let client = Client::builder()
            .redirect(Policy::none())
            .local_address(self.local_ip)
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(7))
            .build()
            .map_err(|_| Problem::Unavailable)?;
        let (mut req, expected) = match publish {
            Some(look) => (
                client.post(self.endpoint.clone())
                    .header("Content-Type", "application/json")
                    .body(look.to_json().map_err(|_| Problem::Rejected)?),
                StatusCode::CREATED,
            ),
            None => (client.get(self.endpoint.clone()), StatusCode::OK),
        };
        if let Some(token) = self.token.as_ref() {
            req = req.bearer_auth(token);
        }
        let response = req.send().map_err(|_| Problem::Unavailable)?;
        match response.status() {
            status if status == expected => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Problem::Auth),
            StatusCode::CONFLICT => return Err(Problem::Duplicate),
            _ => return Err(Problem::Rejected),
        }
        let limit = if publish.is_some() { MAX_LOOK_BYTES as u64 } else { MAX_FEED_BYTES };
        if response.content_length().is_some_and(|size| size > limit) {
            return Err(Problem::TooLarge);
        }
        let mut bytes = Vec::new();
        response.take(limit + 1).read_to_end(&mut bytes).map_err(|_| Problem::Unavailable)?;
        if bytes.len() as u64 > limit { return Err(Problem::TooLarge); }
        Ok(bytes)
    }

    pub fn recent(&self) -> Result<Vec<Look>, Problem> {
        decode_feed(&self.request(None)?)
    }

    pub fn publish(&self, look: &Look) -> Result<(), Problem> {
        let bytes = self.request(Some(look))?;
        let confirmed = Look::from_json(&bytes).map_err(|_| Problem::InvalidResponse)?;
        if &confirmed == look { Ok(()) } else { Err(Problem::InvalidResponse) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = include_str!("../../../assets/community/night-signal.json");

    #[test]
    fn accepts_team_feed_and_fails_closed_on_overflow_or_unknown_data() {
        let json = format!(r#"{{"looks":[{SAMPLE}]}}"#);
        let list = decode_feed(json.as_bytes()).unwrap();
        assert_eq!(list[0].name, "Night Signal");
        assert_eq!(decode_feed(&vec![b' '; 131073]), Err(Problem::TooLarge));
        let many = format!(r#"{{"looks":[{}]}}"#, [SAMPLE; 49].join(","));
        assert_eq!(decode_feed(many.as_bytes()), Err(Problem::TooLarge));
        let invalid = json.replace("\"version\":", "\"file\":\"local\",\"version\":");
        assert_eq!(decode_feed(invalid.as_bytes()), Err(Problem::InvalidResponse));
        assert_eq!(decode_feed(b"[[]]"), Err(Problem::InvalidResponse));
        let repeated = format!(r#"{{"looks":[{SAMPLE},{SAMPLE}]}}"#);
        assert_eq!(decode_feed(repeated.as_bytes()), Err(Problem::InvalidResponse));
    }

    #[test]
    fn restricts_transport_and_never_displays_credentials() {
        for url in ["http://example.org", "https://operator@host", "https://host/?key=secret", "file:///path"] {
            assert!(Hub::new(url, None).is_err());
        }
        let local = Hub::new("http://127.0.0.1:47831", Some("private".into())).unwrap();
        assert_eq!(local.origin(), "http://127.0.0.1:47831");
        assert_eq!(local.endpoint.path(), "/v1/looks");
        assert!(Hub::new("https://community.example.org", None).is_ok());
    }

    /// Run with a fresh, isolated test instance of the included Go Hub.
    #[test]
    #[ignore = "requires disposable loopback Hub"]
    fn roundtrip_against_go_hub() {
        let port = std::env::var("VOIDCAST_TEST_HUB_PORT").unwrap().parse::<u16>().unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let hub = Hub::new(&base, Some("local-test".into())).unwrap();
        assert_eq!(Hub::new(&base, None).unwrap().recent(), Err(Problem::Auth));
        let look = Look::from_json(SAMPLE.as_bytes()).unwrap();
        hub.publish(&look).unwrap();
        assert_eq!(hub.publish(&look), Err(Problem::Duplicate));
        let entries = hub.recent().unwrap();
        assert_eq!(entries, vec![look]);
        let mut ws = crate::workspace::StudioWorkspace::new();
        ws.apply_default_scene();
        let program = ws.clip_matrix.active_slot_per_layer.clone();
        entries[0].stage(&mut ws, 10, false).unwrap();
        assert_eq!(ws.clip_matrix.active_slot_per_layer, program);
        ws.trigger_arena_column(10).unwrap();
        assert_eq!(ws.arena.active_column, Some(10));
        assert_eq!(ws.arena.active_deck, 1);
    }
}
