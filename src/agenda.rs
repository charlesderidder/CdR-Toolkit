use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime};
use reqwest::blocking::Client;

#[derive(Clone, Debug)]
pub struct Event {
    pub start: NaiveDateTime,
    pub summary: String,
    pub location: String,
    pub rrule: Option<String>,
}

pub fn events_from_url(url: &str, limit: usize) -> Result<Vec<Event>> {
    let text = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("CharlesOnderhoud/1.0")
        .build()?
        .get(url)
        .send()?
        .error_for_status()?
        .text()?;
    events_from_ics(&text, limit)
}

pub fn events_from_ics(text: &str, limit: usize) -> Result<Vec<Event>> {
    let lines = unfold(text.lines());
    let mut events = Vec::new();
    let mut in_event = false;
    let mut start = None;
    let mut summary = String::new();
    let mut location = String::new();
    let mut rrule = None;
    for raw in lines {
        let line = raw.trim();
        if line == "BEGIN:VEVENT" {
            in_event = true;
            start = None;
            summary.clear();
            location.clear();
            rrule = None;
        } else if line == "END:VEVENT" {
            if let Some(start) = start {
                events.push(Event {
                    start,
                    summary: if summary.is_empty() {
                        "(zonder titel)".into()
                    } else {
                        summary.clone()
                    },
                    location: location.clone(),
                    rrule: rrule.clone(),
                });
            }
            in_event = false;
        } else if in_event {
            let Some((property, value)) = line.split_once(':') else {
                continue;
            };
            let upper = property.to_ascii_uppercase();
            if upper.starts_with("DTSTART") {
                start = parse_datetime(property, value);
            } else if upper.starts_with("SUMMARY") {
                summary = unescape_ics(value);
            } else if upper.starts_with("LOCATION") {
                location = unescape_ics(value);
            } else if upper.starts_with("RRULE") {
                rrule = Some(value.trim().to_owned());
            }
        }
    }
    let now = Local::now().naive_local();
    expand(
        events,
        now - Duration::days(45),
        now + Duration::days(430),
        limit,
    )
}

fn unfold<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut output: Vec<String> = Vec::new();
    for line in lines {
        if (line.starts_with(' ') || line.starts_with('\t')) && !output.is_empty() {
            output.last_mut().expect("last line").push_str(&line[1..]);
        } else {
            output.push(line.to_owned());
        }
    }
    output
}

fn parse_datetime(property: &str, value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    if property.to_ascii_uppercase().contains("VALUE=DATE")
        || (value.len() == 8 && value.chars().all(|c| c.is_ascii_digit()))
    {
        return NaiveDate::parse_from_str(&value[..8], "%Y%m%d")
            .ok()
            .and_then(|date| date.and_hms_opt(0, 0, 0));
    }
    let local = value.trim_end_matches('Z');
    NaiveDateTime::parse_from_str(local, "%Y%m%dT%H%M%S")
        .ok()
        .or_else(|| NaiveDateTime::parse_from_str(local, "%Y%m%dT%H%M").ok())
}

fn parse_rrule(rule: Option<&str>) -> HashMap<String, String> {
    rule.unwrap_or("")
        .split(';')
        .filter_map(|part| part.split_once('='))
        .map(|(key, value)| {
            (
                key.trim().to_ascii_uppercase(),
                value.trim().to_ascii_uppercase(),
            )
        })
        .collect()
}

fn expand(
    events: Vec<Event>,
    from: NaiveDateTime,
    to: NaiveDateTime,
    limit: usize,
) -> Result<Vec<Event>> {
    let daymap = BTreeMap::from([
        ("MO", 0_u32),
        ("TU", 1),
        ("WE", 2),
        ("TH", 3),
        ("FR", 4),
        ("SA", 5),
        ("SU", 6),
    ]);
    let mut output = Vec::new();
    for event in events {
        let rule = parse_rrule(event.rrule.as_deref());
        if rule.is_empty() {
            if event.start >= from && event.start <= to {
                output.push(event);
            }
            continue;
        }
        let frequency = rule.get("FREQ").map(String::as_str).unwrap_or("");
        let interval = rule
            .get("INTERVAL")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(1)
            .max(1);
        let until = rule
            .get("UNTIL")
            .and_then(|value| parse_datetime("DTSTART", value));
        let bydays: Vec<u32> = rule
            .get("BYDAY")
            .map(|value| {
                value
                    .split(',')
                    .filter_map(|code| daymap.get(code).copied())
                    .collect()
            })
            .unwrap_or_default();
        let bydays = if bydays.is_empty() {
            vec![event.start.weekday().num_days_from_monday()]
        } else {
            bydays
        };
        let mut date = from.date().max(event.start.date());
        while date <= to.date() {
            let occurrence = date.and_time(event.start.time());
            if let Some(until) = until
                && occurrence > until
            {
                break;
            }
            let add = match frequency {
                "DAILY" => (date - event.start.date()).num_days() % interval == 0,
                "WEEKLY" => {
                    let weeks = (date - event.start.date()).num_days() / 7;
                    weeks % interval == 0 && bydays.contains(&date.weekday().num_days_from_monday())
                }
                _ => {
                    if event.start >= from && event.start <= to {
                        output.push(event.clone());
                    }
                    false
                }
            };
            if add && occurrence >= from {
                let mut occurrence_event = event.clone();
                occurrence_event.start = occurrence;
                output.push(occurrence_event);
                if output.len() >= limit {
                    break;
                }
            }
            date += Duration::days(1);
        }
        if output.len() >= limit {
            break;
        }
    }
    output.sort_by_key(|event| event.start);
    output.truncate(limit);
    Ok(output)
}

fn unescape_ics(value: &str) -> String {
    value
        .replace("\\n", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
}

#[cfg(test)]
mod tests {
    use super::events_from_ics;
    use chrono::{Duration, Local};

    #[test]
    fn unfolds_and_parses_ics() {
        let date = (Local::now() + Duration::days(1))
            .format("%Y%m%dT120000Z")
            .to_string();
        let events = events_from_ics(
            &format!(
                "BEGIN:VEVENT\r\nDTSTART:{date}\r\nSUMMARY:Demo\r\n \u{61}fspraak\r\nEND:VEVENT\r\n"
            ),
            10,
        )
        .unwrap();
        assert_eq!(events[0].summary, "Demoafspraak");
    }
}
