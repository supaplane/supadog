//! Remote peer client for the read-only supadog API. Observe-only.

use serde_json::Value;

use crate::config::{Paths, load_remotes};

pub fn fetch_json(url: &str, token: Option<&str>, path: &str) -> (bool, Value, Option<String>) {
    let target = format!("{}{}", url.trim_end_matches('/'), path);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(6)))
        .build()
        .into();
    let mut request = agent.get(&target).header("Accept", "application/json");
    if let Some(token) = token
        && !token.is_empty()
    {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    match request.call() {
        Ok(mut resp) => {
            let body: Result<Value, _> = resp.body_mut().read_json();
            match body {
                Ok(v) => (true, v, None),
                Err(e) => (false, Value::Null, Some(e.to_string())),
            }
        }
        Err(ureq::Error::StatusCode(code)) => (false, Value::Null, Some(format!("HTTP {code}"))),
        Err(e) => (
            false,
            Value::Null,
            Some(crate::util::truncate(&e.to_string(), 180)),
        ),
    }
}

pub fn remote_names(paths: &Paths) -> Vec<String> {
    load_remotes(paths).keys().cloned().collect()
}

pub fn fetch_remote(paths: &Paths, name: &str, path: &str) -> (bool, Value, Option<String>) {
    let remotes = load_remotes(paths);
    match remotes.get(name) {
        None => (false, Value::Null, Some(format!("unknown remote: {name}"))),
        Some(peer) => fetch_json(
            peer["url"].as_str().unwrap_or(""),
            peer["token"].as_str(),
            path,
        ),
    }
}

pub fn fetch_all(paths: &Paths, path: &str) -> Vec<(String, bool, Value, Option<String>)> {
    load_remotes(paths)
        .iter()
        .map(|(name, peer)| {
            let (ok, data, err) = fetch_json(
                peer["url"].as_str().unwrap_or(""),
                peer["token"].as_str(),
                path,
            );
            (name.clone(), ok, if ok { data } else { Value::Null }, err)
        })
        .collect()
}
