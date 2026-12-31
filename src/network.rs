use std::time::Duration;

use reqwest::blocking::Client;

use crate::logger::{LogLevel, Logger};
use crate::process::{capture, run_stream};

pub fn show_ip_info(log: &Logger) -> bool {
    log.log("=== IP-adres & netwerkinfo ===", LogLevel::Step);
    let code =
        run_stream("ipconfig", &["/all"], |line| log.log(line, LogLevel::Info)).unwrap_or(-1);
    external_ip(log);
    code == 0
}

pub fn flush_dns(log: &Logger) -> bool {
    log.log("=== DNS-cache opschonen ===", LogLevel::Step);
    let ok = run_stream("ipconfig", &["/flushdns"], |line| {
        log.log(line, LogLevel::Info)
    })
    .unwrap_or(-1)
        == 0;
    log.log(
        if ok {
            "DNS-cache opgeschoond."
        } else {
            "DNS opschonen mislukt."
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Error
        },
    );
    ok
}

pub fn diagnose(log: &Logger) -> bool {
    log.log("=== Netwerkdiagnose ===", LogLevel::Step);
    let mut tests = Vec::new();
    if let Some(gateway) = default_gateway() {
        tests.push((
            format!("Ping standaardgateway ({gateway})"),
            vec!["ping".to_owned(), "-n".into(), "2".into(), gateway],
        ));
    } else {
        log.log(
            "Standaardgateway niet gevonden; gateway-test overgeslagen.",
            LogLevel::Warning,
        );
    }
    tests.push((
        "Ping internet (8.8.8.8)".to_owned(),
        vec!["ping".into(), "-n".into(), "2".into(), "8.8.8.8".into()],
    ));
    tests.push((
        "DNS-test (nslookup google.com)".to_owned(),
        vec!["nslookup".into(), "google.com".into()],
    ));
    let mut failures = 0;
    for (name, args) in tests {
        log.log(format!("--- {name} ---"), LogLevel::Info);
        if run_stream(&args[0], &args[1..], |line| log.log(line, LogLevel::Info)).unwrap_or(-1) != 0
        {
            failures += 1;
            log.log(format!("{name}: MISLUKT."), LogLevel::Warning);
        }
    }
    let ok = failures == 0;
    log.log(
        if ok {
            "Diagnose voltooid: alles in orde.".to_owned()
        } else {
            format!("Diagnose voltooid: {failures} test(s) mislukt.")
        },
        if ok {
            LogLevel::Success
        } else {
            LogLevel::Warning
        },
    );
    ok
}

pub fn reset(log: &Logger) -> bool {
    log.log("=== Netwerk volledig resetten ===", LogLevel::Step);
    log.log(
        "Let op: de netwerkverbinding valt kort weg. Herstart de pc daarna.",
        LogLevel::Warning,
    );
    let steps: [(&str, &[&str]); 5] = [
        ("DNS-cache legen", &["ipconfig", "/flushdns"]),
        ("IP-adres vrijgeven", &["ipconfig", "/release"]),
        ("Nieuw IP-adres aanvragen", &["ipconfig", "/renew"]),
        ("Winsock-catalogus resetten", &["netsh", "winsock", "reset"]),
        ("TCP/IP-stack resetten", &["netsh", "int", "ip", "reset"]),
    ];
    let mut failures = 0;
    for (name, args) in steps {
        log.log(format!("--- {name} ---"), LogLevel::Info);
        if run_stream(args[0], &args[1..], |line| log.log(line, LogLevel::Info)).unwrap_or(-1) != 0
        {
            failures += 1;
        }
    }
    log.log(
        format!("Netwerk-reset klaar met {failures} mislukte stap(pen). Herstart aanbevolen."),
        if failures == 0 {
            LogLevel::Success
        } else {
            LogLevel::Warning
        },
    );
    failures == 0
}

fn external_ip(log: &Logger) {
    match Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("CharlesOnderhoud")
        .build()
        .and_then(|client| client.get("https://api.ipify.org").send())
    {
        Ok(response) => match response.text() {
            Ok(address) => log.log(format!("Extern IP-adres: {address}"), LogLevel::Success),
            Err(error) => log.log(
                format!("Extern IP lezen mislukt: {error}"),
                LogLevel::Warning,
            ),
        },
        Err(_) => log.log(
            "Extern IP-adres kon niet opgehaald worden (geen internet?).",
            LogLevel::Warning,
        ),
    }
}

fn default_gateway() -> Option<String> {
    capture(
        "powershell.exe",
        &[
            "-NoProfile",
            "-Command",
            "(Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object RouteMetric | Select-Object -First 1).NextHop",
        ],
    )
    .ok()
    .map(|text| text.trim().to_owned())
    .filter(|text| !text.is_empty())
}
