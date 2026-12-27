//! What a model provider's error says: the message for a person, and when a limit ends. omp passes
//! errors on as text: `429 {"error":{"message":…}} retry-after-ms=…`, once it gave up with
//! `Provider requested …ms wait, exceeds … Original error: ` in front.

use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(crate) struct ProviderError {
    /// The provider's own words, without the machine text around them.
    pub message: String,
    /// It is a limit that ends then (Unix ms). `None`: no limit, or its end is not known.
    pub until: Option<i64>,
}

/// Read `text`, which arrived at `now`.
pub(crate) fn read(text: &str, now: i64) -> ProviderError {
    let text = text.trim();
    let text = text.strip_prefix("Retries exhausted:").map_or(text, str::trim_start);
    let (gave_up, original) = match text.split_once("Original error:") {
        Some((gave_up, original)) => (gave_up, original.trim_start()),
        None => ("", text),
    };
    let original = original.split("raw-http-request=").next().unwrap_or_default();
    let wait = number_after(original, "retry-after-ms=");
    let original = original.split("retry-after-ms=").next().unwrap_or_default().trim();
    let status = original.split_whitespace().next().and_then(|word| word.parse::<u16>().ok()).filter(|code| (400..600).contains(code));
    let body = original.find('{').and_then(|at| serde_json::Deserializer::from_str(&original[at..]).into_iter::<Value>().next()?.ok());
    let message = body.as_ref().and_then(message_of).unwrap_or(original);
    let message = if message.is_empty() { "the request failed" } else { message };
    let kind = body.as_ref().and_then(|b| b.pointer("/error/type").or_else(|| b.pointer("/error/status"))).and_then(Value::as_str).unwrap_or_default();
    let hay = format!("{message} {kind}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| hay.contains(word));
    let limit = (status == Some(429) || has(&["rate limit", "rate_limit", "ratelimit", "too many requests", "usage limit", "quota", "resource_exhausted", "resource exhausted"]))
        && !matches!(status, Some(401..=403))
        && !has(&["credit balance", "billing", "insufficient_quota", "payment"]);
    let until = limit.then(|| end(message, wait, gave_up, now)).flatten().filter(|until| *until > now);
    // Without a body only the first line is known to be for people.
    let message = if body.is_some() { message } else { message.lines().next().unwrap_or_default() };
    ProviderError { message: message.split_whitespace().collect::<Vec<_>>().join(" "), until }
}

fn end(message: &str, wait: Option<i64>, gave_up: &str, now: i64) -> Option<i64> {
    if let Some(at) = date_in(message) {
        return Some(at);
    }
    // How long omp would have to wait is less where another login of the host is free earlier. By
    // itself it proves nothing: without a word from the provider omp guesses.
    let wait = wait.or_else(|| relative_in(message))?;
    let shorter = ["Provider requested ", "Retry requires "].iter().find_map(|before| number_after(gave_up, before));
    Some(now.saturating_add(shorter.map_or(wait, |ms| ms.min(wait))))
}

fn message_of(body: &Value) -> Option<&str> {
    let error = &body["error"];
    [error, &error["message"], &body["message"], &body["detail"]].into_iter().find_map(Value::as_str).map(str::trim).filter(|m| !m.is_empty())
}

/// The whole number right after `before`.
fn number_after(text: &str, before: &str) -> Option<i64> {
    let rest = &text[text.find(before)? + before.len()..];
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

/// `2026-11-01 at 00:00 UTC`, `2026-11-01T00:00:00Z`, `2026-11-01 00:00 GMT`.
fn date_in(text: &str) -> Option<i64> {
    let words = text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',')).filter(|w| !w.is_empty() && *w != "at");
    let words: Vec<&str> = words
        .flat_map(|word| match word.split_once('T') {
            Some((date, clock)) if date.parse::<jiff::civil::Date>().is_ok() => [Some(date), Some(clock)],
            _ => [Some(word), None],
        })
        .flatten()
        .collect();
    words.windows(2).enumerate().find_map(|(i, pair)| {
        let date = pair[0].parse::<jiff::civil::Date>().ok()?;
        let clock = pair[1].trim_end_matches('.');
        let zoned = clock.ends_with('Z') || words.get(i + 2).is_some_and(|zone| matches!(zone.trim_end_matches('.'), "UTC" | "GMT" | "Z"));
        let at: jiff::civil::DateTime = format!("{date}T{}", clock.trim_end_matches('Z')).parse().ok()?;
        let at = at.to_zoned(jiff::tz::TimeZone::UTC).ok()?;
        zoned.then(|| at.timestamp().as_millisecond())
    })
}

/// `try again in ~158 min`, `Try again in 20s`: milliseconds.
fn relative_in(text: &str) -> Option<i64> {
    let text = text.to_lowercase();
    let rest = text[text.find("try again in")? + "try again in".len()..].trim_start_matches([' ', '~']);
    let digits = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    let n: f64 = rest[..digits].parse().ok()?;
    let unit = match rest[digits..].trim_start() {
        unit if unit.starts_with("ms") => 1.0,
        unit if unit.starts_with('s') => 1000.0,
        unit if unit.starts_with('m') => 60_000.0,
        unit if unit.starts_with('h') => 3_600_000.0,
        _ => return None,
    };
    Some((n * unit) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_323_562_650;
    const BODY: &str = r#"429 {"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your account's rate limit. Please try again later."},"request_id":"req_1"} retry-after-ms="#;

    fn until(text: &str) -> Option<i64> {
        read(text, NOW).until
    }

    #[test]
    fn a_limit_ends_when_the_provider_says() {
        let raw = format!("{BODY}7837000");
        assert_eq!(read(&raw, NOW), ProviderError { message: "This request would exceed your account's rate limit. Please try again later.".into(), until: Some(NOW + 7_837_000) });
        let gave_up = |ms: &str| format!("Retries exhausted: {ms}ms wait, exceeds retry.maxDelayMs (300000ms). Original error: {raw}");
        assert_eq!(read(&gave_up("Provider requested 7837000"), NOW), read(&raw, NOW));
        // Another login of the host is free earlier.
        assert_eq!(until(&gave_up("Retry requires 2673098")), Some(NOW + 2_673_098));
        assert_eq!(until("You have hit your ChatGPT usage limit (plus plan). Try again in ~158 min."), Some(NOW + 158 * 60_000));
        assert_eq!(until("429 Too Many Requests: try again in 20s"), Some(NOW + 20_000));
        let quota = r#"400 {"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified API usage limits. You will regain access on 2027-01-01 at 00:00 UTC."}}"#;
        let first = "2027-01-01T00:00:00Z".parse::<jiff::Timestamp>().unwrap().as_millisecond();
        assert_eq!(until(quota), Some(first));
        // omp's half an hour is a guess: the date counts.
        assert_eq!(until(&format!("Provider requested 1800000ms wait, exceeds retry.maxDelayMs (300000ms). Original error: {quota}\nraw-http-request=/x/1.json")), Some(first));
        assert_eq!(until("Usage limit reached, resets 2027-01-01T00:00:00Z"), Some(first));
    }

    #[test]
    fn anything_else_is_no_pause() {
        for text in [
            r#"401 {"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            r#"400 {"error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the API."}} retry-after-ms=5000"#,
            r#"429 {"error":{"type":"insufficient_quota","message":"You exceeded your current quota, please check your plan and billing details."}} retry-after-ms=5000"#,
            r#"403 {"error":{"message":"rate limit policy"}} retry-after-ms=5000"#,
            // No end, only omp's guess.
            r#"Provider requested 1800000ms wait, exceeds retry.maxDelayMs (300000ms). Original error: 429 {"error":{"message":"Usage limit reached"}}"#,
            // Over already.
            "Usage limit reached. You will regain access on 2026-11-01 at 00:00 UTC.",
            "529 overloaded retry-after-ms=9000",
            "",
        ] {
            assert_eq!(until(text), None, "{text}");
        }
        assert_eq!(read(r#"401 {"error":{"message":"invalid x-api-key"}}"#, NOW).message, "invalid x-api-key");
        assert_eq!(read("omp exited", NOW).message, "omp exited");
        assert_eq!(read("", NOW).message, "the request failed");
    }
}
