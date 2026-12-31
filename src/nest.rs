use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use tiny_http::{Response, Server};
use url::Url;

use crate::config;
use crate::crypto;
use crate::logger::{LogLevel, Logger};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const API: &str = "https://smartdevicemanagement.googleapis.com/v1";
const SCOPE: &str = "https://www.googleapis.com/auth/sdm.service";

static TOKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);

#[derive(Clone, Debug)]
pub struct Config {
    pub client_id: String,
    pub client_secret: String,
    pub project_id: String,
    pub refresh_token: String,
}

impl Config {
    pub fn connected(&self) -> bool {
        !self.refresh_token.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub name: String,
    pub device_id: String,
    pub protocols: Vec<String>,
}

pub fn config() -> Config {
    let value = config::get("nest_cfg").unwrap_or_else(|| serde_json::json!({}));
    let text = |key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned()
    };
    Config {
        client_id: crypto::decrypt(&text("client_id")),
        client_secret: crypto::decrypt(&text("client_secret")),
        project_id: text("project_id"),
        refresh_token: crypto::decrypt(&text("refresh_token")),
    }
}

pub fn save_config(
    client_id: &str,
    client_secret: &str,
    project_id: &str,
    refresh_token: Option<&str>,
) -> Result<()> {
    let old = config();
    config::set(
        "nest_cfg",
        serde_json::json!({
            "client_id": crypto::encrypt(client_id.trim())?,
            "client_secret": crypto::encrypt(client_secret.trim())?,
            "project_id": project_id.trim(),
            "refresh_token": crypto::encrypt(refresh_token.unwrap_or(&old.refresh_token).trim())?
        }),
    )
}

pub fn disconnect() -> Result<()> {
    *TOKEN.lock().expect("Nest token") = None;
    config::set("nest_cfg", serde_json::json!({}))
}

pub fn login(log: &Logger) -> Result<bool> {
    let cfg = config();
    if cfg.client_id.is_empty() || cfg.client_secret.is_empty() {
        log.log(
            "Vul eerst client-ID en client-secret in en klik op Opslaan.",
            LogLevel::Error,
        );
        return Ok(false);
    }
    let server = Server::http("127.0.0.1:0").map_err(|error| anyhow::anyhow!("{error}"))?;
    let port = server
        .server_addr()
        .to_ip()
        .context("lokale callback heeft geen IP-adres")?
        .port();
    let redirect = format!("http://127.0.0.1:{port}");
    let mut url = Url::parse(AUTH_URL)?;
    url.query_pairs_mut()
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &redirect)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPE)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    log.log(
        "Browser geopend voor Google Nest-inloggen...",
        LogLevel::Info,
    );
    open::that(url.as_str())?;
    let callback = server
        .recv_timeout(Duration::from_secs(240))?
        .context("geen reactie van Google binnen 4 minuten")?;
    let callback_url = Url::parse(&format!("http://127.0.0.1{}", callback.url()))?;
    let query: HashMap<_, _> = callback_url.query_pairs().into_owned().collect();
    let _ = callback.respond(Response::from_string(
        "<h3 style='font-family:sans-serif;text-align:center'>Koppeling gelukt; sluit dit venster.</h3>",
    ));
    if let Some(error) = query.get("error") {
        log.log(
            format!("Google-login afgebroken: {error}"),
            LogLevel::Warning,
        );
        return Ok(false);
    }
    let code = query
        .get("code")
        .context("Google gaf geen OAuth-code terug")?;
    let response: serde_json::Value = client()?
        .post(TOKEN_URL)
        .form(&[
            ("code", code.as_str()),
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("redirect_uri", redirect.as_str()),
            ("grant_type", "authorization_code"),
        ])
        .send()?
        .error_for_status()?
        .json()?;
    let refresh = response
        .get("refresh_token")
        .and_then(|value| value.as_str())
        .context("Google gaf geen refresh-token terug")?;
    save_config(
        &cfg.client_id,
        &cfg.client_secret,
        &cfg.project_id,
        Some(refresh),
    )?;
    log.log(
        "Google-account gekoppeld. Klik op 'Camera's ophalen'.",
        LogLevel::Success,
    );
    Ok(true)
}

pub fn cameras() -> Result<Vec<Camera>> {
    let cfg = config();
    if cfg.project_id.is_empty() {
        anyhow::bail!("Project-ID ontbreekt in de instellingen");
    }
    if !cfg
        .project_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        anyhow::bail!("Project-ID is ongeldig; gebruik de UUID uit Device Access");
    }
    let data = api_get(&format!("/enterprises/{}/devices", cfg.project_id))?;
    let mut result = Vec::new();
    for device in data
        .get("devices")
        .and_then(|value| value.as_array())
        .into_iter()
        .flatten()
    {
        let traits = device.get("traits").and_then(|value| value.as_object());
        let Some(live) = traits.and_then(|map| map.get("sdm.devices.traits.CameraLiveStream"))
        else {
            continue;
        };
        let info = traits.and_then(|map| map.get("sdm.devices.traits.Info"));
        let name = info
            .and_then(|value| value.get("customName"))
            .and_then(|value| value.as_str())
            .or_else(|| {
                device
                    .get("parentRelations")
                    .and_then(|value| value.as_array())
                    .and_then(|items| items.first())
                    .and_then(|item| item.get("displayName"))
                    .and_then(|value| value.as_str())
            })
            .or_else(|| device.get("name").and_then(|value| value.as_str()))
            .unwrap_or("Nest-camera")
            .to_owned();
        result.push(Camera {
            name,
            device_id: device
                .get("name")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_owned(),
            protocols: live
                .get("supportedProtocols")
                .and_then(|value| value.as_array())
                .into_iter()
                .flatten()
                .filter_map(|value| value.as_str().map(ToOwned::to_owned))
                .collect(),
        });
    }
    Ok(result)
}

pub fn generate_rtsp(device_id: &str) -> Result<(String, String)> {
    let data = api_post(
        &format!("/{device_id}:executeCommand"),
        serde_json::json!({
            "command": "sdm.devices.commands.CameraLiveStream.GenerateRtspStream",
            "params": {}
        }),
    )?;
    let results = data.get("results").context("Nest-resultaat ontbreekt")?;
    Ok((
        results
            .get("streamUrls")
            .and_then(|value| value.get("rtspUrl"))
            .and_then(|value| value.as_str())
            .context("Nest gaf geen RTSP-URL")?
            .to_owned(),
        results
            .get("streamExtensionToken")
            .and_then(|value| value.as_str())
            .context("Nest gaf geen extension-token")?
            .to_owned(),
    ))
}

pub fn extend_rtsp(device_id: &str, extension_token: &str) -> Result<String> {
    let data = api_post(
        &format!("/{device_id}:executeCommand"),
        serde_json::json!({
            "command": "sdm.devices.commands.CameraLiveStream.ExtendRtspStream",
            "params": {"streamExtensionToken": extension_token}
        }),
    )?;
    data.get("results")
        .and_then(|value| value.get("streamExtensionToken"))
        .and_then(|value| value.as_str())
        .map(ToOwned::to_owned)
        .context("Nest gaf geen nieuwe extension-token")
}

fn api_get(path: &str) -> Result<serde_json::Value> {
    client()?
        .get(format!("{API}{path}"))
        .bearer_auth(access_token()?)
        .send()?
        .error_for_status()?
        .json()
        .map_err(Into::into)
}

fn api_post(path: &str, body: serde_json::Value) -> Result<serde_json::Value> {
    client()?
        .post(format!("{API}{path}"))
        .bearer_auth(access_token()?)
        .json(&body)
        .send()?
        .error_for_status()?
        .json()
        .map_err(Into::into)
}

fn access_token() -> Result<String> {
    if let Some((token, expiry)) = TOKEN.lock().expect("Nest token").as_ref()
        && *expiry > Instant::now() + Duration::from_secs(60)
    {
        return Ok(token.clone());
    }
    let cfg = config();
    if cfg.refresh_token.is_empty() {
        anyhow::bail!("Google Nest is niet gekoppeld");
    }
    let response: serde_json::Value = client()?
        .post(TOKEN_URL)
        .form(&[
            ("client_id", cfg.client_id.as_str()),
            ("client_secret", cfg.client_secret.as_str()),
            ("refresh_token", cfg.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()?
        .error_for_status()?
        .json()?;
    let token = response
        .get("access_token")
        .and_then(|value| value.as_str())
        .context("Google gaf geen access-token")?
        .to_owned();
    let seconds = response
        .get("expires_in")
        .and_then(|value| value.as_u64())
        .unwrap_or(3600);
    *TOKEN.lock().expect("Nest token") =
        Some((token.clone(), Instant::now() + Duration::from_secs(seconds)));
    Ok(token)
}

fn client() -> Result<Client> {
    Ok(Client::builder().timeout(Duration::from_secs(30)).build()?)
}

pub const INSTRUCTIONS: &str = "Nest-camera's toevoegen\n\n1. Activeer Smart Device Management API in Google Cloud.\n2. Maak een OAuth-client van het type Desktop-app.\n3. Registreer een Device Access-project en koppel je OAuth-client.\n4. Vul Client-ID, Client-secret en het Device Access project-ID (UUID) in.\n5. Klik op Opslaan, daarna op Inloggen met Google en Camera's ophalen.\n\nDe camera's moeten onder hetzelfde Google-account in de Google Home-app staan.";
