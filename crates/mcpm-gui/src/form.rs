//! Edit/add form state for one server, and its conversion to and from `ServerConfig`.

use std::collections::BTreeMap;

use mcpm_core::model::{InstanceMode, ServerConfig, Transport, valid_server_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Stdio,
    Http,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerForm {
    /// `Some` while editing an existing server (id is then fixed).
    pub editing: Option<String>,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub command: String,
    /// One argument per line.
    pub args: String,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub url: String,
    /// Shortcut for `Authorization: Bearer <token>`; kept out of `headers`.
    pub bearer: String,
    pub headers: Vec<(String, String)>,
    pub mode: InstanceMode,
    pub enabled: bool,
    pub pinned: Vec<String>,
    pub harnesses: Vec<String>,
    /// Seconds to wait for `initialize`/`tools/list`; empty = default.
    pub start_timeout: String,
    /// Minutes without a call before the child is stopped; empty = default, 0 = never.
    pub idle_timeout: String,
}

impl Default for ServerForm {
    fn default() -> Self {
        Self {
            editing: None,
            id: String::new(),
            name: String::new(),
            kind: Kind::Stdio,
            command: String::new(),
            args: String::new(),
            cwd: String::new(),
            env: Vec::new(),
            url: String::new(),
            bearer: String::new(),
            headers: Vec::new(),
            mode: InstanceMode::Shared,
            enabled: true,
            pinned: Vec::new(),
            harnesses: Vec::new(),
            start_timeout: String::new(),
            idle_timeout: String::new(),
        }
    }
}

fn pairs(m: &BTreeMap<String, String>) -> Vec<(String, String)> {
    m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// What the daemon shows in place of a secret; saving it back keeps the stored value.
const MASK: &str = "••••";
const AUTH: &str = "authorization";

/// Splits the bearer token out of the header rows: `Authorization: Bearer x` -> `x`.
/// A masked `Authorization` value is kept as the mask so saving still keeps the stored one.
fn split_bearer(headers: &BTreeMap<String, String>) -> (String, Vec<(String, String)>) {
    let mut bearer = String::new();
    let mut rest = Vec::new();
    for (k, v) in headers {
        let is_auth = k.trim().eq_ignore_ascii_case(AUTH);
        let v_trim = v.trim();
        let token = v_trim
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("bearer "))
            .map(|_| v_trim[7..].trim());
        match (is_auth, token) {
            (true, Some(t)) if bearer.is_empty() => bearer = t.to_string(),
            (true, None) if v == MASK && bearer.is_empty() => bearer = MASK.to_string(),
            _ => rest.push((k.clone(), v.clone())),
        }
    }
    (bearer, rest)
}

/// Accepts a pasted bare token or a whole `Bearer <token>` / `Authorization: Bearer <token>`.
fn clean_bearer(raw: &str) -> String {
    let t = raw.trim();
    let t = t
        .get(..14)
        .filter(|p| p.eq_ignore_ascii_case("authorization:"))
        .map_or(t, |_| t[14..].trim());
    t.get(..7)
        .filter(|p| p.eq_ignore_ascii_case("bearer "))
        .map_or(t, |_| t[7..].trim())
        .to_string()
}

fn to_map(rows: &[(String, String)]) -> BTreeMap<String, String> {
    rows.iter()
        .filter(|(k, _)| !k.trim().is_empty())
        .map(|(k, v)| (k.trim().to_string(), v.clone()))
        .collect()
}

fn trim_punct(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '<' | '>'))
}

fn str_map(v: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    v.and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

impl ServerForm {
    /// Fills the form from pasted text: a JSON server entry (`{"url": ..}`, `{"command": ..}`, or
    /// `{"mcpServers": {"name": {..}}}`), or loose text holding an `http(s)` URL and a bearer
    /// token (a copied connection panel, `curl -H "Authorization: Bearer ..."`, ...).
    /// Returns false, changing nothing, when no endpoint or command was found.
    pub fn fill_from_paste(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.starts_with('{')
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(text)
        {
            return self.fill_from_json(&v);
        }
        let words: Vec<&str> = text.split_whitespace().map(trim_punct).collect();
        let Some(url) = words
            .iter()
            .find(|w| w.starts_with("http://") || w.starts_with("https://"))
        else {
            return false;
        };
        let mut token = None;
        for (i, w) in words.iter().enumerate() {
            if w.eq_ignore_ascii_case("bearer") {
                let mut j = i + 1;
                // "Bearer Token  c8195…" (a labelled value) as well as "Bearer c8195…".
                while words
                    .get(j)
                    .is_some_and(|n| n.eq_ignore_ascii_case("token") || *n == ":")
                {
                    j += 1;
                }
                token = words.get(j).map(|t| t.to_string());
                break;
            }
        }
        // Otherwise the one long token-looking word (a UUID, `sk-…`) that is not the URL.
        let token = token.or_else(|| {
            let mut likely = words.iter().filter(|w| {
                w.len() >= 16
                    && !w.contains("://")
                    && w.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            });
            let first = likely.next()?;
            likely.next().is_none().then(|| first.to_string())
        });
        self.kind = Kind::Http;
        self.url = url.to_string();
        if let Some(t) = token {
            self.bearer = clean_bearer(&t);
        }
        true
    }

    fn fill_from_json(&mut self, v: &serde_json::Value) -> bool {
        use serde_json::Value;
        // Unwrap `{"mcpServers": {"name": {..}}}` (or `servers`) to the single entry.
        let mut entry = v;
        let mut name = None;
        for key in ["mcpServers", "servers"] {
            if let Some(map) = v.get(key).and_then(Value::as_object)
                && let Some((n, e)) = map.iter().next()
            {
                name = Some(n.clone());
                entry = e;
            }
        }
        let url = entry
            .get("url")
            .or_else(|| entry.get("serverUrl"))
            .and_then(Value::as_str);
        let command = entry.get("command").and_then(Value::as_str);
        if url.is_none() && command.is_none() {
            return false;
        }
        if let Some(url) = url {
            self.kind = Kind::Http;
            self.url = url.trim().to_string();
            let (bearer, rest) = split_bearer(&str_map(entry.get("headers")));
            self.bearer = bearer;
            self.headers = rest;
        } else if let Some(command) = command {
            self.kind = Kind::Stdio;
            self.command = command.to_string();
            self.args = entry
                .get("args")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            self.env = pairs(&str_map(entry.get("env")));
        }
        if self.id.trim().is_empty()
            && let Some(n) = name.filter(|n| valid_server_id(n))
        {
            self.id = n;
        }
        true
    }

    pub fn from_config(c: &ServerConfig) -> Self {
        let mut f = Self {
            editing: Some(c.id.clone()),
            id: c.id.clone(),
            name: c.name.clone(),
            mode: c.mode,
            enabled: c.enabled,
            pinned: c.pinned_tools.clone(),
            harnesses: c.harnesses.clone(),
            start_timeout: c
                .start_timeout_secs
                .map(|n| n.to_string())
                .unwrap_or_default(),
            idle_timeout: c
                .idle_timeout_mins
                .map(|n| n.to_string())
                .unwrap_or_default(),
            ..Self::default()
        };
        f.load_transport(&c.transport);
        f
    }

    /// Replaces command/args/env/url/headers (used when toggling secret reveal).
    pub fn load_transport(&mut self, t: &Transport) {
        match t {
            Transport::Stdio {
                command,
                args,
                env,
                cwd,
            } => {
                self.kind = Kind::Stdio;
                self.command = command.clone();
                self.args = args.join("\n");
                self.cwd = cwd.clone().unwrap_or_default();
                self.env = pairs(env);
            }
            Transport::Http { url, headers } => {
                self.kind = Kind::Http;
                self.url = url.clone();
                (self.bearer, self.headers) = split_bearer(headers);
            }
        }
    }

    pub fn to_config(&self) -> Result<ServerConfig, String> {
        let id = self.id.trim().to_string();
        if !valid_server_id(&id) {
            return Err(
                "id: use letters, digits, `-` or `_` (max 48, must start with a letter or digit)"
                    .into(),
            );
        }
        let transport = match self.kind {
            Kind::Stdio => {
                let command = self.command.trim().to_string();
                if command.is_empty() {
                    return Err("command is required".into());
                }
                let args = self
                    .args
                    .lines()
                    .map(|l| l.trim_end_matches('\r'))
                    .filter(|l| !l.trim().is_empty())
                    .map(str::to_string)
                    .collect();
                let cwd = self.cwd.trim();
                Transport::Stdio {
                    command,
                    args,
                    env: to_map(&self.env),
                    cwd: (!cwd.is_empty()).then(|| cwd.to_string()),
                }
            }
            Kind::Http => {
                let url = self.url.trim().to_string();
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    return Err("url must start with http:// or https://".into());
                }
                let mut headers = to_map(&self.headers);
                let bearer = clean_bearer(&self.bearer);
                if !bearer.is_empty() {
                    headers.retain(|k, _| !k.eq_ignore_ascii_case(AUTH));
                    let value = if bearer == MASK {
                        bearer
                    } else {
                        format!("Bearer {bearer}")
                    };
                    headers.insert("Authorization".into(), value);
                }
                Transport::Http { url, headers }
            }
        };
        let name = self.name.trim();
        Ok(ServerConfig {
            name: if name.is_empty() {
                id.clone()
            } else {
                name.to_string()
            },
            id,
            transport,
            enabled: self.enabled,
            mode: self.mode,
            pinned_tools: self.pinned.clone(),
            harnesses: self.harnesses.clone(),
            start_timeout_secs: self
                .start_timeout
                .trim()
                .parse()
                .ok()
                .filter(|n: &u32| *n > 0),
            idle_timeout_mins: self.idle_timeout.trim().parse().ok(),
            // The daemon keeps the stored origin on update; new servers have none.
            origin: None,
            install: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio() -> ServerForm {
        ServerForm {
            id: "fs".into(),
            command: "npx".into(),
            args: "-y\n@x/server\n\n".into(),
            env: vec![("K".into(), "v".into()), (" ".into(), "ignored".into())],
            ..Default::default()
        }
    }

    #[test]
    fn stdio_form_to_config() {
        let c = stdio().to_config().unwrap();
        assert_eq!(c.name, "fs");
        let Transport::Stdio {
            command,
            args,
            env,
            cwd,
        } = c.transport
        else {
            panic!()
        };
        assert_eq!(
            (command.as_str(), args.len(), env.len(), cwd),
            ("npx", 2, 1, None)
        );
    }

    #[test]
    fn validation_errors() {
        let mut f = stdio();
        f.id = "Bad Id".into();
        assert!(f.to_config().unwrap_err().starts_with("id:"));
        let mut f = stdio();
        f.command = " ".into();
        assert!(f.to_config().is_err());
        let f = ServerForm {
            id: "h".into(),
            kind: Kind::Http,
            url: "ftp://x".into(),
            ..Default::default()
        };
        assert!(f.to_config().is_err());
    }

    #[test]
    fn bearer_token_becomes_authorization_header() {
        let mut f = ServerForm {
            id: "h".into(),
            kind: Kind::Http,
            url: "http://127.0.0.1:2587/mcp".into(),
            bearer: " Authorization: Bearer abc-123 ".into(),
            headers: vec![
                ("authorization".into(), "old".into()),
                ("X-A".into(), "1".into()),
            ],
            ..Default::default()
        };
        let c = f.to_config().unwrap();
        let Transport::Http { headers, .. } = &c.transport else {
            panic!()
        };
        assert_eq!(headers["Authorization"], "Bearer abc-123");
        assert_eq!(headers.len(), 2);
        // Loading it back moves the token to its own field.
        f = ServerForm::from_config(&c);
        assert_eq!(f.bearer, "abc-123");
        assert_eq!(f.headers, vec![("X-A".to_string(), "1".to_string())]);
        // A bare token and a masked one both survive.
        f.bearer = "bare".into();
        assert_eq!(f.to_config().unwrap().transport, {
            let mut h = headers.clone();
            h.insert("Authorization".into(), "Bearer bare".into());
            Transport::Http {
                url: "http://127.0.0.1:2587/mcp".into(),
                headers: h,
            }
        });
        f.bearer = MASK.into();
        let Transport::Http { headers, .. } = f.to_config().unwrap().transport else {
            panic!()
        };
        assert_eq!(headers["Authorization"], MASK);
        // Non-bearer Authorization stays a plain header row.
        let basic = BTreeMap::from([("Authorization".to_string(), "Basic xyz".to_string())]);
        let (b, rest) = split_bearer(&basic);
        assert!(b.is_empty() && rest.len() == 1);
    }

    #[test]
    fn paste_reads_a_copied_connection_panel() {
        let mut f = ServerForm::default();
        assert!(f.fill_from_paste(
            "Connection\nPort 2587\nEndpoint http://127.0.0.1:2587/mcp\n\
             Bearer Token c81950d2-d152-49cf-a922-0a09888dc09b"
        ));
        assert_eq!(f.kind, Kind::Http);
        assert_eq!(f.url, "http://127.0.0.1:2587/mcp");
        assert_eq!(f.bearer, "c81950d2-d152-49cf-a922-0a09888dc09b");
    }

    #[test]
    fn paste_reads_curl_headers_and_bare_tokens() {
        let mut f = ServerForm::default();
        assert!(f.fill_from_paste(r#"curl "https://h.io/mcp" -H "Authorization: Bearer abc123""#));
        assert_eq!(
            (f.url.as_str(), f.bearer.as_str()),
            ("https://h.io/mcp", "abc123")
        );
        let mut f = ServerForm::default();
        assert!(f.fill_from_paste("https://h.io/mcp  0123456789abcdef0123"));
        assert_eq!(f.bearer, "0123456789abcdef0123");
        let mut f = ServerForm::default();
        assert!(!f.fill_from_paste("just some words"));
        assert_eq!(f, ServerForm::default());
    }

    #[test]
    fn paste_reads_json_entries() {
        let mut f = ServerForm::default();
        assert!(f.fill_from_paste(
            r#"{"mcpServers":{"foo":{"url":"http://h/mcp","headers":{"Authorization":"Bearer t0k","X-A":"1"}}}}"#
        ));
        assert_eq!((f.id.as_str(), f.bearer.as_str()), ("foo", "t0k"));
        assert_eq!(f.headers, vec![("X-A".to_string(), "1".to_string())]);
        let mut f = ServerForm::default();
        assert!(f.fill_from_paste(r#"{"command":"npx","args":["-y","x"],"env":{"K":"v"}}"#));
        assert_eq!(
            (f.kind, f.command.as_str(), f.args.as_str()),
            (Kind::Stdio, "npx", "-y\nx")
        );
        assert_eq!(f.env, vec![("K".to_string(), "v".to_string())]);
    }

    #[test]
    fn round_trips_through_config() {
        let f = ServerForm {
            id: "web".into(),
            name: "Web".into(),
            kind: Kind::Http,
            url: "https://h/mcp".into(),
            headers: vec![("Authorization".into(), "••••".into())],
            mode: InstanceMode::Session,
            pinned: vec!["a".into()],
            harnesses: vec!["claude".into()],
            start_timeout: "90".into(),
            idle_timeout: "0".into(),
            ..Default::default()
        };
        let c = f.to_config().unwrap();
        let back = ServerForm::from_config(&c);
        assert_eq!(back.editing.as_deref(), Some("web"));
        assert_eq!(back.to_config().unwrap(), c);
        assert_eq!(c.start_timeout_secs, Some(90));
        assert_eq!(c.idle_timeout_mins, Some(0));
    }
}
