use super::*;
use crate::{config, crypto};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Role {
    Admin,
    Support,
    #[default]
    Guest,
}
impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Admin => "Beheerder",
            Self::Support => "Ondersteuning",
            Self::Guest => "Gast",
        }
    }
    pub(super) fn permits(self, path: &str) -> bool {
        match path {
            "/" | "/rtc" | "/stats" | "/screen.jpg" | "/stream.mjpg" | "/config" | "/monitors" => {
                true
            }
            "/input" | "/quality" | "/resolution" | "/monitor" => self != Self::Guest,
            _ => self == Self::Admin,
        }
    }
}

pub fn extra_accounts() -> Vec<Value> {
    config::get("remote_users")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}
pub fn account_role(row: &Value) -> Role {
    if row["role"] == "Support" {
        Role::Support
    } else {
        Role::Guest
    }
}
pub fn store_accounts(users: Vec<Value>) -> Result<()> {
    config::set("remote_users", Value::Array(users))
}
pub(super) fn accounts(owner: RemoteCredentials) -> HashMap<String, (RemoteCredentials, Role)> {
    let mut all = HashMap::from([(owner.username.clone(), (owner, Role::Admin))]);
    for row in extra_accounts() {
        let (Some(name), Some(hash), Some(secret)) = (
            row["username"].as_str(),
            row["password_hash"].as_str(),
            row["totp_secret"].as_str(),
        ) else {
            continue;
        };
        let secret = crypto::decrypt(secret);
        if name.is_empty() || secret.is_empty() || hash.is_empty() {
            continue;
        }
        all.entry(name.into()).or_insert((
            RemoteCredentials {
                username: name.into(),
                password_hash: hash.into(),
                totp_secret: secret,
            },
            account_role(&row),
        ));
    }
    all
}

#[derive(Clone, serde::Serialize)]
pub struct Session {
    pub id: String,
    pub username: String,
    pub role: Role,
    pub ip: String,
    pub since: String,
    pub recent: bool,
    #[serde(skip)]
    pub(super) seen: Instant,
    #[serde(skip)]
    pub(super) expires: Instant,
}
impl Session {
    pub(super) fn new(username: String, role: Role, request: &Request) -> Self {
        Self {
            id: random_token(),
            seen: Instant::now(),
            recent: true,
            username,
            role,
            ip: request
                .remote_addr()
                .map(|addr| addr.ip().to_string())
                .unwrap_or_default(),
            since: chrono::Local::now().format("%d-%m %H:%M").to_string(),
            expires: Instant::now() + Duration::from_secs(8 * 3600),
        }
    }
}

impl RemoteState {
    pub(super) fn sessions_list(&self) -> Vec<Session> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, s| s.expires > Instant::now());
        let mut list: Vec<_> = sessions.values().cloned().collect();
        for s in &mut list {
            s.recent = s.seen.elapsed() < Duration::from_secs(15);
        }
        list.sort_by_key(|s| s.expires);
        list
    }
    pub(super) fn revoke(&self, id: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, s| s.id != id);
        if sessions.is_empty() {
            self.audio_enabled.store(false, Ordering::Relaxed)
        }
    }
}
impl RemoteServer {
    pub fn sessions(&self) -> Vec<Session> {
        self.state
            .as_ref()
            .map(|s| s.sessions_list())
            .unwrap_or_default()
    }
    pub fn revoke(&self, id: &str) {
        if let Some(s) = &self.state {
            s.revoke(id)
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Computer {
    pub name: String,
    pub host: String,
    pub mac: String,
}
fn magic_packet(mac: &str) -> Result<[u8; 102]> {
    let bytes = hex::decode(mac.replace([':', '-'], "")).context("Ongeldig MAC-adres")?;
    anyhow::ensure!(
        bytes.len() == 6 && bytes[0] & 1 == 0 && bytes.iter().any(|b| *b != 0),
        "Gebruik een geldig MAC-adres van de netwerkkaart."
    );
    let mut packet = [255; 102];
    for part in packet[6..].chunks_exact_mut(6) {
        part.copy_from_slice(&bytes)
    }
    Ok(packet)
}
impl Computer {
    pub fn url(&self) -> Result<String> {
        let host = self.host.trim();
        anyhow::ensure!(
            !host.is_empty()
                && host.len() <= 253
                && host.split('.').all(|label| !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')),
            "Gebruik een hostnaam of IPv4-adres zonder poort of pad."
        );
        let url = Url::parse(&format!("http://{host}:{PORT}/"))?;
        anyhow::ensure!(
            url.host_str().is_some_and(|h| h.eq_ignore_ascii_case(host)),
            "Ongeldig adres"
        );
        Ok(url.to_string())
    }
    pub fn wake(&self) -> Result<()> {
        let packet = magic_packet(&self.mac)?;
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.set_broadcast(true)?;
        socket.send_to(&packet, ("255.255.255.255", 9))?;
        Ok(())
    }
}
pub fn computers() -> Vec<Computer> {
    config::get("remote_computers")
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}
static BOOK: Mutex<()> = Mutex::new(());
pub fn manage_computer(action: &str, mut pc: Computer) -> Result<()> {
    let _lock = BOOK.lock().unwrap();
    let mut list = computers();
    pc.host = pc.host.trim().to_ascii_lowercase();
    pc.name = pc.name.trim().into();
    pc.mac = pc.mac.trim().to_uppercase();
    pc.url()?;
    let index = list.iter().position(|v| v.host == pc.host);
    match action {
        "save" => {
            anyhow::ensure!(
                (1..=64).contains(&pc.name.chars().count()),
                "Vul een naam in van maximaal 64 tekens."
            );
            if !pc.mac.is_empty() {
                magic_packet(&pc.mac)?;
            }
            if let Some(i) = index {
                list[i] = pc
            } else {
                list.push(pc)
            }
        }
        "delete" => {
            list.remove(index.context("Computer niet gevonden")?);
        }
        "wake" => return list[index.context("Computer niet gevonden")?].wake(),
        _ => anyhow::bail!("Onbekende actie"),
    }
    config::set("remote_computers", json!(list))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permissions_are_enforced_by_route() {
        for path in [
            "/fs/list",
            "/fs/transfer",
            "/clipboard-get",
            "/audio",
            "/sessions",
            "/computers",
            "/unknown",
        ] {
            assert!(Role::Admin.permits(path));
            assert!(!Role::Support.permits(path));
            assert!(!Role::Guest.permits(path));
        }
        assert!(Role::Guest.permits("/rtc"));
        assert!(!Role::Guest.permits("/input"));
        assert!(Role::Support.permits("/input"));
        assert_eq!(account_role(&json!({"role":"Admin"})), Role::Guest);
    }
    #[test]
    fn wol_packet() {
        let packet = magic_packet("02:11:22:33:44:55").unwrap();
        assert_eq!(packet[..6], [255; 6]);
        assert_eq!(packet[6..], [2, 17, 34, 51, 68, 85].repeat(16));
        for bad in ["", "00:00:00:00:00:00", "ff:ff:ff:ff:ff:ff", "01-02-03"] {
            assert!(magic_packet(bad).is_err())
        }
    }
    #[test]
    fn validates_book_targets() {
        for host in [
            "example.org/path",
            "user@pc",
            "javascript:alert(1)",
            "10.0.0.1:99",
            "",
        ] {
            assert!(
                Computer {
                    host: host.into(),
                    ..Default::default()
                }
                .url()
                .is_err()
            )
        }
        assert_eq!(
            Computer {
                host: "PC.local".into(),
                ..Default::default()
            }
            .url()
            .unwrap(),
            "http://pc.local:8765/"
        );
    }
}
