//! Pure view-model logic for the supadog desktop window.
//! Kept free of GPUI types so it is unit-testable without launching a window.

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrimaryView {
    Health,
    Workloads,
    Sessions,
    Stuck,
    Remotes,
    Doctor,
}

/// Displayed RSS label. Pooled sessions never show a per-chat RSS copied from a pool.
pub fn session_rss_label(session: &Value) -> String {
    if session["shared_pool"].as_bool() == Some(true) {
        return match session["reported_rss_mb"].as_f64() {
            Some(reported) => format!("pooled (reported {reported:.0} MB, not summed)"),
            None => "pooled".to_string(),
        };
    }
    match session["rss_mb"].as_f64() {
        Some(mb) => format!("{mb:.0} MB"),
        None => "-".to_string(),
    }
}

pub fn workload_rss_label(workload: &Value) -> String {
    match workload["rss_mb"].as_f64() {
        Some(mb) => format!("{mb:.0} MB"),
        None => "-".to_string(),
    }
}

/// Whether destructive/local action controls should be enabled for the shown peer.
pub fn actions_enabled(is_remote: bool) -> bool {
    !is_remote
}

#[allow(dead_code)]
pub fn filter_sessions(sessions: &[Value], harness: Option<&str>) -> Vec<Value> {
    match harness {
        None => sessions.to_vec(),
        Some(h) => sessions
            .iter()
            .filter(|s| s["harness"].as_str() == Some(h))
            .cloned()
            .collect(),
    }
}

#[allow(dead_code)]
pub fn stale_label(status: &Value, now_age_seconds: Option<f64>) -> Option<String> {
    let stale_after = status["stale_after_seconds"].as_f64().unwrap_or(120.0);
    match now_age_seconds {
        None => Some("no snapshot yet".to_string()),
        Some(age) if age > stale_after => Some(format!("stale ({age:.0}s old)")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pooled_session_never_shows_copied_rss() {
        let pooled = json!({"shared_pool": true, "rss_mb": null, "reported_rss_mb": 512.0});
        let label = session_rss_label(&pooled);
        assert!(label.contains("pooled"), "{label}");
        assert!(label.contains("not summed"), "{label}");
        let bare_pool = json!({"shared_pool": true, "rss_mb": null, "reported_rss_mb": null});
        assert_eq!(session_rss_label(&bare_pool), "pooled");
        let unique = json!({"shared_pool": false, "rss_mb": 128.0});
        assert_eq!(session_rss_label(&unique), "128 MB");
    }

    #[test]
    fn sessions_filter_and_remote_action_gating() {
        let sessions = vec![
            json!({"harness": "ao", "id": "a"}),
            json!({"harness": "claude", "id": "c"}),
        ];
        assert_eq!(filter_sessions(&sessions, Some("claude")).len(), 1);
        assert_eq!(filter_sessions(&sessions, None).len(), 2);
        assert!(!actions_enabled(true));
        assert!(actions_enabled(false));
    }

    #[test]
    fn stale_presentation() {
        let status = json!({"stale_after_seconds": 120});
        assert_eq!(stale_label(&status, Some(30.0)), None);
        assert!(stale_label(&status, Some(300.0)).unwrap().contains("stale"));
        assert!(stale_label(&status, None).is_some());
    }
}
