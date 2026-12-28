//! A page the phone opens to send missing files. It runs only while the app shows its QR code.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::lang::lang;
use crate::recover::{FileHash, MissingFiles};

/// Where the platform the phone reported when linking is saved.
pub const PLATFORM_SETTING: &str = "phone_platform";

/// Which app the linked phone uses, from names such as android, smba, iphone and smbi
/// ("smb" is WhatsApp Business). None where the name does not tell.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PhoneApp {
    pub business: Option<bool>,
    pub iphone: Option<bool>,
}

impl PhoneApp {
    pub fn from_platform(name: Option<&str>) -> Self {
        let (business, iphone) = match name.map(str::to_ascii_lowercase).as_deref() {
            Some("android") => (Some(false), Some(false)),
            Some("smba") => (Some(true), Some(false)),
            Some("iphone") => (Some(false), Some(true)),
            Some("smbi") => (Some(true), Some(true)),
            _ => (None, None),
        };
        Self { business, iphone }
    }
}

pub enum PhoneEvent {
    Ready { url: String },
    Opened,
    /// The page is still open. Phones pause it while they read a big folder.
    Here,
    /// The user came back from choosing a folder; the browser may still be reading it.
    Back,
    /// The user chose a folder, and how long the browser took to read it.
    Picked { files: usize, seconds: u64 },
    /// It checked one of the groups it makes, from most to least likely.
    Group { group: usize, files: usize, matches: usize, seconds: u64 },
    Checking { done: usize, total: usize },
    Sending { done: usize, total: usize },
    /// Files recovered so far.
    Recovered(usize),
    /// The phone went through the files the user chose.
    Finished {
        checked: usize,
        /// Whether the folder was the one of WhatsApp Business, if its names told.
        business: Option<bool>,
    },
    Failed(String),
}

struct Shared<F> {
    missing: Mutex<MissingFiles>,
    total: usize,
    /// Uploads are checked here first, on the same disk as the exports.
    temp_dir: PathBuf,
    app: PhoneApp,
    send: F,
    /// Open connections outlive the server task, so they have to check this.
    closed: AtomicBool,
}

struct CloseOnDrop<F>(Arc<Shared<F>>);

impl<F> Drop for CloseOnDrop<F> {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::SeqCst);
    }
}

type SharedState<F> = State<Arc<Shared<F>>>;

/// Addresses of this computer, the most likely to be reachable from the phone first.
pub fn addresses() -> Vec<Ipv4Addr> {
    let found = if_addrs::get_if_addrs().unwrap_or_default();
    let found = found.iter().filter_map(|interface| match &interface.addr {
        if_addrs::IfAddr::V4(v4) => Some((interface.name.as_str(), v4.ip, v4.prefixlen)),
        if_addrs::IfAddr::V6(_) => None,
    });
    sort_addresses(found.collect(), way_out())
}

/// The address used to go out to the internet, which with a VPN is the one of the VPN.
fn way_out() -> Option<Ipv4Addr> {
    // Connecting a UDP socket sends nothing: it only picks the interface
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

fn sort_addresses(found: Vec<(&str, Ipv4Addr, u8)>, way_out: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    // Networks that only exist inside this computer, or that go somewhere else
    const VIRTUAL: [&str; 12] = [
        "docker", "br-", "veth", "virbr", "vbox", "virtualbox", "vmware", "vmnet", "vethernet",
        "wsl", "hyper-v", "loopback",
    ];
    const VPN: [&str; 7] = ["tun", "tap", "wg", "vpn", "proton", "tailscale", "wireguard"];
    let mut ranked: Vec<_> = found
        .into_iter()
        .filter(|(_, ip, _)| !ip.is_loopback() && !ip.is_link_local())
        .map(|(name, ip, prefix)| {
            let name = name.to_lowercase();
            let is = |list: &[&str]| list.iter().any(|word| name.contains(word));
            let [a, b, ..] = ip.octets();
            let shared = a == 100 && (64..128).contains(&b);
            // A home network has room for other devices; a tunnel is often a single address
            let group = if is(&VPN) || shared || prefix >= 31 {
                2
            } else if is(&VIRTUAL) {
                3
            } else {
                match a {
                    192 => 0,
                    _ => 1,
                }
            };
            (group, Some(ip) != way_out, ip)
        })
        .collect();
    ranked.sort();
    ranked.dedup();
    ranked.into_iter().map(|(_, _, ip)| ip).collect()
}

/// The one to show, going round when there are several. The user can force one.
fn local_address(choice: usize) -> Result<IpAddr> {
    if let Ok(address) = std::env::var("WA_EXPORT_ADDRESS")
        && !address.trim().is_empty()
    {
        return address.trim().parse().context("WA_EXPORT_ADDRESS is not an IP address");
    }
    let addresses = addresses();
    anyhow::ensure!(!addresses.is_empty(), "this computer is not connected to a network");
    Ok(addresses[choice % addresses.len()].into())
}

/// Serves until the task is dropped.
pub async fn serve<F>(
    missing: MissingFiles,
    temp_dir: PathBuf,
    app: PhoneApp,
    address: usize,
    send: F,
)
where
    F: Fn(PhoneEvent) + Clone + Send + Sync + 'static,
{
    let failed = send.clone();
    let result = async {
        let listener = TcpListener::bind(SocketAddr::new(local_address(address)?, 0)).await?;
        serve_on(listener, missing, temp_dir, app, send).await
    };
    if let Err(e) = result.await {
        failed(PhoneEvent::Failed(format!("{e:#}")));
    }
}

async fn serve_on<F>(
    listener: TcpListener,
    missing: MissingFiles,
    temp_dir: PathBuf,
    phone_app: PhoneApp,
    send: F,
) -> Result<()>
where
    F: Fn(PhoneEvent) + Clone + Send + Sync + 'static,
{
    std::fs::create_dir_all(&temp_dir)?;
    // Whoever has the link can send files, so nobody must be able to guess it
    let mut secret = [0u8; 16];
    getrandom::fill(&mut secret).map_err(|e| anyhow::anyhow!("no random numbers: {e}"))?;
    let secret = hex::encode(secret);
    let url = format!("http://{}/{secret}", listener.local_addr()?);

    let shared = Arc::new(Shared {
        total: missing.len(),
        missing: Mutex::new(missing),
        temp_dir,
        app: phone_app,
        send,
        closed: AtomicBool::new(false),
    });
    let _close = CloseOnDrop(Arc::clone(&shared));
    let app = Router::new()
        .route(&format!("/{secret}"), get(page::<F>))
        .route(&format!("/{secret}/sizes"), get(sizes::<F>))
        .route(&format!("/{secret}/file"), post(receive::<F>))
        .route(&format!("/{secret}/status"), post(status::<F>))
        .with_state(Arc::clone(&shared));
    (shared.send)(PhoneEvent::Ready { url });
    axum::serve(listener, app).await?;
    Ok(())
}

async fn page<F: Fn(PhoneEvent)>(State(shared): SharedState<F>) -> impl IntoResponse {
    (shared.send)(PhoneEvent::Opened);
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'",
            ),
        ],
        include_str!("phone.html").replace("__LANG__", lang().code()),
    )
}

/// Sizes of the files still missing, so the phone only sends what can match.
async fn sizes<F>(State(shared): SharedState<F>) -> Response {
    if shared.closed.load(Ordering::SeqCst) {
        return StatusCode::GONE.into_response();
    }
    let missing = shared.missing.lock().await;
    let mut sizes: Vec<_> = missing.sizes().into_iter().collect();
    sizes.sort_unstable();
    let body = serde_json::json!({
        "sizes": sizes,
        "missing": missing.len(),
        "hopeful": missing.hopeful(),
        "kinds": missing.kinds(),
        "days": missing.days(),
        "business": shared.app.business,
    });
    json(body)
}

#[derive(serde::Deserialize)]
#[serde(tag = "stage", rename_all = "lowercase")]
enum PhoneStatus {
    Here,
    Back,
    Picked { files: usize, seconds: u64 },
    Group { group: usize, files: usize, matches: usize, seconds: u64 },
    Checking { done: usize, total: usize },
    Sending { done: usize, total: usize },
    Finished { checked: usize, business: Option<bool> },
}

async fn status<F: Fn(PhoneEvent)>(State(shared): SharedState<F>, body: Body) -> StatusCode {
    let Ok(bytes) = axum::body::to_bytes(body, 1024).await else { return StatusCode::BAD_REQUEST };
    let Ok(status) = serde_json::from_slice(&bytes) else { return StatusCode::BAD_REQUEST };
    if shared.closed.load(Ordering::SeqCst) {
        return StatusCode::GONE;
    }
    (shared.send)(match status {
        PhoneStatus::Here => PhoneEvent::Here,
        PhoneStatus::Back => PhoneEvent::Back,
        PhoneStatus::Picked { files, seconds } => PhoneEvent::Picked { files, seconds },
        PhoneStatus::Group { group, files, matches, seconds } => {
            PhoneEvent::Group { group, files, matches, seconds }
        }
        PhoneStatus::Checking { done, total } => PhoneEvent::Checking { done, total },
        PhoneStatus::Sending { done, total } => PhoneEvent::Sending { done, total },
        PhoneStatus::Finished { checked, business } => PhoneEvent::Finished { checked, business },
    });
    StatusCode::NO_CONTENT
}

fn json(body: serde_json::Value) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

async fn receive<F: Fn(PhoneEvent)>(
    State(shared): SharedState<F>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if shared.closed.load(Ordering::SeqCst) {
        return StatusCode::GONE.into_response();
    }
    let size = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let wanted = shared.missing.lock().await.sizes();
    let Some(size) = size.filter(|s| wanted.contains(s)) else {
        return (StatusCode::BAD_REQUEST, "not a missing file").into_response();
    };
    match store_upload(&shared, size, body).await {
        Ok(matched) => json(serde_json::json!({ "matched": matched })),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")).into_response(),
    }
}

async fn store_upload<F: Fn(PhoneEvent)>(shared: &Shared<F>, size: u64, body: Body) -> Result<bool> {
    // Deleted when dropped: also if the phone disconnects halfway
    let mut temp = tempfile::NamedTempFile::new_in(&shared.temp_dir)?;
    let (mut hasher, mut received) = (Sha256::new(), 0u64);
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.context("the phone stopped sending")?;
        received += chunk.len() as u64;
        anyhow::ensure!(received <= size, "more data than announced");
        hasher.update(&chunk);
        temp.write_all(&chunk)?;
    }
    anyhow::ensure!(received == size, "the file is incomplete");
    temp.flush()?;
    let mut missing = shared.missing.lock().await;
    let matched = missing.accept(&FileHash::from(hasher.finalize()), temp.path())?;
    if matched {
        (shared.send)(PhoneEvent::Recovered(shared.total - missing.len()));
    }
    Ok(matched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MessageKind;
    use tokio::sync::mpsc::unbounded_channel;

    #[test]
    fn prefers_the_home_network_over_vpns_and_virtual_ones() {
        let ip = |text: &str| text.parse::<Ipv4Addr>().unwrap();
        // Windows with Proton VPN on, which is the way out
        let found = vec![
            ("ProtonVPN", ip("10.2.0.2"), 32),
            ("vEthernet (WSL)", ip("172.29.160.1"), 20),
            ("Tailscale", ip("100.101.102.103"), 32),
            ("Ethernet", ip("192.168.1.35"), 24),
            ("Loopback", ip("127.0.0.1"), 8),
        ];
        let sorted = sort_addresses(found, Some(ip("10.2.0.2")));
        assert_eq!(sorted[0], ip("192.168.1.35"));
        assert_eq!(sorted.len(), 4, "the others can still be chosen");

        // Names that do not tell: the size of the network does
        let found = vec![("{A1}", ip("10.2.0.2"), 32), ("{B2}", ip("10.0.0.7"), 24)];
        assert_eq!(sort_addresses(found, Some(ip("10.2.0.2")))[0], ip("10.0.0.7"));
        // Two home networks: the one with internet
        let found = vec![("eth0", ip("192.168.1.5"), 24), ("wlan0", ip("192.168.7.9"), 24)];
        assert_eq!(sort_addresses(found, Some(ip("192.168.7.9")))[0], ip("192.168.7.9"));
    }

    #[test]
    fn knows_the_app_only_from_known_platforms() {
        let app = |name| PhoneApp::from_platform(Some(name));
        assert_eq!(app("android").business, Some(false));
        assert_eq!(app("SMBA"), PhoneApp { business: Some(true), iphone: Some(false) });
        assert_eq!(app("iphone").iphone, Some(true));
        assert_eq!(app("something new"), PhoneApp::default());
        assert_eq!(PhoneApp::from_platform(None), PhoneApp::default());
    }

    #[tokio::test]
    async fn accepts_only_missing_files_and_only_with_the_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let destination = tmp.path().join("chat/media/voice.ogg");
        let mut missing = MissingFiles::default();
        missing.add(Sha256::digest(b"the voice").into(), 9, MessageKind::Voice, 1796688000, destination.clone());

        let (tx, mut rx) = unbounded_channel();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uploads = tmp.path().join("uploads");
        let server = tokio::spawn(serve_on(listener, missing, uploads.clone(), PhoneApp::from_platform(Some("smba")), move |e| {
            let _ = tx.send(e);
        }));
        let Some(PhoneEvent::Ready { url }) = rx.recv().await else { panic!("not ready") };

        let http = reqwest::Client::new();
        let status = |url: String| {
            let http = http.clone();
            async move { http.get(url).send().await.unwrap().status().as_u16() }
        };
        let root = url.rsplit_once('/').unwrap().0;
        for guess in ["", "/sizes", "/00000000000000000000000000000000"] {
            assert_eq!(status(format!("{root}{guess}")).await, 404, "{guess}");
        }
        assert_eq!(status(url.clone()).await, 200);
        assert!(matches!(rx.recv().await, Some(PhoneEvent::Opened)));
        let sizes = http.get(format!("{url}/sizes")).send().await.unwrap().text().await.unwrap();
        assert!(sizes.contains("[9]") && sizes.contains(r#""business":true"#) && sizes.contains(r#""voice":1"#), "{sizes}");

        let upload = |bytes: &'static [u8]| {
            let request = http.post(format!("{url}/file")).body(bytes);
            async move {
                let response = request.send().await.unwrap();
                (response.status().as_u16(), response.text().await.unwrap())
            }
        };
        assert_eq!(upload(b"another size").await.0, 400);
        assert_eq!(upload(b"not voice").await, (200, r#"{"matched":false}"#.to_string()));
        assert!(!destination.exists());
        assert_eq!(upload(b"the voice").await, (200, r#"{"matched":true}"#.to_string()));
        assert_eq!(std::fs::read(&destination).unwrap(), b"the voice");
        assert!(matches!(rx.recv().await, Some(PhoneEvent::Recovered(1))));
        assert_eq!(upload(b"the voice").await.0, 400, "no longer missing");
        assert_eq!(std::fs::read_dir(&uploads).unwrap().count(), 0, "nothing left behind");

        let report = http.post(format!("{url}/status")).body(r#"{"stage":"here"}"#);
        assert_eq!(report.send().await.unwrap().status().as_u16(), 204);
        assert!(matches!(rx.recv().await, Some(PhoneEvent::Here)));
        let group = r#"{"stage":"group","group":1,"files":90,"matches":3,"seconds":4}"#;
        assert_eq!(http.post(format!("{url}/status")).body(group).send().await.unwrap().status().as_u16(), 204);
        assert!(matches!(rx.recv().await, Some(PhoneEvent::Group { group: 1, files: 90, matches: 3, seconds: 4 })));
        let report = http.post(format!("{url}/status")).body(r#"{"stage":"finished","checked":333}"#);
        assert_eq!(report.send().await.unwrap().status().as_u16(), 204);
        assert!(matches!(rx.recv().await, Some(PhoneEvent::Finished { checked: 333, business: None })));
        // Closing the screen also ends connections that were already open
        server.abort();
        let _ = server.await;
        let late = http.get(format!("{url}/sizes")).send().await;
        assert!(late.is_err() || late.unwrap().status().as_u16() == 410);
    }
}
