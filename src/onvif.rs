use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use rand::RngCore;
use reqwest::blocking::Client;
use roxmltree::Document;
use sha1::{Digest, Sha1};

#[derive(Clone, Debug)]
pub struct Profile {
    pub token: String,
    pub name: String,
    pub media_url: String,
}

pub fn profiles(ip: &str, port: u16, username: &str, password: &str) -> Result<Vec<Profile>> {
    let device_url = format!("http://{ip}:{port}/onvif/device_service");
    let capabilities = soap(
        &device_url,
        r#"<GetCapabilities xmlns="http://www.onvif.org/ver10/device/wsdl"><Category>Media</Category></GetCapabilities>"#,
        username,
        password,
    )?;
    let media_url = capabilities
        .descendants()
        .find(|node| node.tag_name().name() == "XAddr")
        .and_then(|node| node.text())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| device_url.replace("device_service", "media_service"));
    let profiles_xml = soap(
        &media_url,
        r#"<GetProfiles xmlns="http://www.onvif.org/ver10/media/wsdl"/>"#,
        username,
        password,
    )?;
    let mut profiles = Vec::new();
    for profile in profiles_xml
        .descendants()
        .filter(|node| node.tag_name().name() == "Profiles")
    {
        profiles.push(Profile {
            token: profile.attribute("token").unwrap_or("").to_owned(),
            name: local_element(&profile, "Name")
                .and_then(|node| node.text())
                .unwrap_or("profiel")
                .to_owned(),
            media_url: media_url.clone(),
        });
    }
    if profiles.is_empty() {
        anyhow::bail!("de camera meldt geen video-profielen");
    }
    Ok(profiles)
}

pub fn stream_url(profile: &Profile, username: &str, password: &str) -> Result<String> {
    let body = format!(
        r#"<GetStreamUri xmlns="http://www.onvif.org/ver10/media/wsdl"><StreamSetup><Stream xmlns="http://www.onvif.org/ver10/schema">RTP-Unicast</Stream><Transport xmlns="http://www.onvif.org/ver10/schema"><Protocol>RTSP</Protocol></Transport></StreamSetup><ProfileToken>{}</ProfileToken></GetStreamUri>"#,
        profile.token
    );
    let response = soap(&profile.media_url, &body, username, password)?;
    let mut url = response
        .descendants()
        .find(|node| node.tag_name().name() == "Uri")
        .and_then(|node| node.text())
        .context("camera gaf geen RTSP-URL terug")?
        .to_owned();
    if !username.is_empty()
        && !url.contains('@')
        && let Some((scheme, rest)) = url.split_once("://")
    {
        url = format!(
            "{scheme}://{}:{}@{rest}",
            urlencoding::encode(username),
            urlencoding::encode(password)
        );
    }
    Ok(url)
}

fn soap<'a>(url: &str, body: &str, username: &str, password: &str) -> Result<Document<'a>> {
    let header = security_header(username, password);
    let envelope = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><soap:Envelope xmlns:soap="http://www.w3.org/2003/05/soap-envelope">{header}<soap:Body>{body}</soap:Body></soap:Envelope>"#
    );
    let xml = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?
        .post(url)
        .header("Content-Type", "application/soap+xml; charset=utf-8")
        .body(envelope)
        .send()?
        .error_for_status()?
        .text()?;
    Document::parse(Box::leak(xml.into_boxed_str())).map_err(Into::into)
}

fn security_header(username: &str, password: &str) -> String {
    if username.is_empty() {
        return String::new();
    }
    let mut nonce = [0; 16];
    rand::rng().fill_bytes(&mut nonce);
    let created = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut digest = Sha1::new();
    digest.update(nonce);
    digest.update(created.as_bytes());
    digest.update(password.as_bytes());
    format!(
        r#"<soap:Header><wsse:Security xmlns:wsse="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd"><wsse:UsernameToken><wsse:Username>{username}</wsse:Username><wsse:Password Type="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-username-token-profile-1.0#PasswordDigest">{}</wsse:Password><wsse:Nonce EncodingType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary">{}</wsse:Nonce><wsu:Created xmlns:wsu="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd">{created}</wsu:Created></wsse:UsernameToken></wsse:Security></soap:Header>"#,
        base64::engine::general_purpose::STANDARD.encode(digest.finalize()),
        base64::engine::general_purpose::STANDARD.encode(nonce)
    )
}

fn local_element<'a, 'input>(
    node: &'a roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.descendants()
        .find(|element| element.tag_name().name() == name)
}
