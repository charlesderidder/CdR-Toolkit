use std::net::UdpSocket;
use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::blocking::Client;
use roxmltree::Document;

pub const PORT: u16 = 8765;

static STATE: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

pub fn local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|socket| {
            socket.connect("8.8.8.8:80")?;
            socket.local_addr()
        })
        .map(|address| address.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

pub fn public_ip() -> Result<String> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("CharlesOnderhoud")
        .build()?
        .get("https://api.ipify.org")
        .send()?
        .error_for_status()?
        .text()?
        .trim()
        .to_owned())
}

pub fn open_port(port: u16) -> Result<bool> {
    let Some(location) = discover()? else {
        return Ok(false);
    };
    let (control, service_type) = control_url(&location)?;
    soap(
        &control,
        &service_type,
        "AddPortMapping",
        &[
            ("NewRemoteHost", ""),
            ("NewExternalPort", &port.to_string()),
            ("NewProtocol", "TCP"),
            ("NewInternalPort", &port.to_string()),
            ("NewInternalClient", &local_ip()),
            ("NewEnabled", "1"),
            ("NewPortMappingDescription", "CdR Toolkit Remote"),
            ("NewLeaseDuration", "0"),
        ],
    )?;
    *STATE.lock().expect("UPnP state") = Some((control, service_type));
    Ok(true)
}

pub fn close_port(port: u16) -> Result<()> {
    let Some((control, service_type)) = STATE.lock().expect("UPnP state").clone() else {
        return Ok(());
    };
    soap(
        &control,
        &service_type,
        "DeletePortMapping",
        &[
            ("NewRemoteHost", ""),
            ("NewExternalPort", &port.to_string()),
            ("NewProtocol", "TCP"),
        ],
    )?;
    *STATE.lock().expect("UPnP state") = None;
    Ok(())
}

fn discover() -> Result<Option<String>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    let message = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
    socket.send_to(message.as_bytes(), "239.255.255.250:1900")?;
    let mut buffer = [0; 2048];
    let Ok((count, _)) = socket.recv_from(&mut buffer) else {
        return Ok(None);
    };
    Ok(String::from_utf8_lossy(&buffer[..count])
        .lines()
        .find_map(|line| {
            line.strip_prefix("LOCATION:")
                .or_else(|| line.strip_prefix("Location:"))
                .or_else(|| line.strip_prefix("location:"))
                .map(str::trim)
                .map(ToOwned::to_owned)
        }))
}

fn control_url(location: &str) -> Result<(String, String)> {
    let xml = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?
        .get(location)
        .send()?
        .error_for_status()?
        .text()?;
    let document = Document::parse(&xml)?;
    for service in document
        .descendants()
        .filter(|node| node.tag_name().name() == "service")
    {
        let service_type = service
            .children()
            .find(|node| node.tag_name().name() == "serviceType")
            .and_then(|node| node.text())
            .unwrap_or("");
        if !(service_type.contains("WANIPConnection") || service_type.contains("WANPPPConnection"))
        {
            continue;
        }
        let control = service
            .children()
            .find(|node| node.tag_name().name() == "controlURL")
            .and_then(|node| node.text())
            .context("UPnP controlURL ontbreekt")?;
        let result = if control.starts_with("http") {
            control.to_owned()
        } else {
            let base = url::Url::parse(location)?;
            format!(
                "{}://{}{}",
                base.scheme(),
                base.host_str().context("routerhost ontbreekt")?,
                if control.starts_with('/') {
                    control.to_owned()
                } else {
                    format!("/{control}")
                }
            )
        };
        return Ok((result, service_type.to_owned()));
    }
    anyhow::bail!("geen WANIPConnection-service gevonden")
}

fn soap(url: &str, service_type: &str, action: &str, args: &[(&str, &str)]) -> Result<()> {
    let body_args = args
        .iter()
        .map(|(key, value)| format!("<{key}>{value}</{key}>"))
        .collect::<String>();
    let body = format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{service_type}">{body_args}</u:{action}></s:Body></s:Envelope>"#
    );
    Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?
        .post(url)
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", format!("\"{service_type}#{action}\""))
        .body(body)
        .send()?
        .error_for_status()?;
    Ok(())
}
