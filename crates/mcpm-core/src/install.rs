//! Recognises `uvx` / `npx` commands that can be turned into a local install. Pure parsing: the
//! daemon runs the install, the window uses it to decide whether to offer the button.
//!
//! Deliberately strict: a flag we do not understand means "not installable", never a guess.

use crate::model::PackageManager;

#[derive(Debug, Clone, PartialEq)]
pub struct InstallPlan {
    pub manager: PackageManager,
    /// What to hand `uv tool install` / `npm install -g`.
    pub package: String,
    /// uv: the executable the package provides. npm: the package name without its version.
    pub name: String,
    /// Extra install flags (`--with x`, `--python 3.12`).
    pub flags: Vec<String>,
    /// The arguments that belong to the server itself.
    pub server_args: Vec<String>,
    /// The `uvx` / `npx` that was found; the installer sits next to it.
    pub runner: String,
}

/// `C:\x\npx.CMD` -> `npx`.
fn stem(command: &str) -> String {
    let file = command.rsplit(['\\', '/']).next().unwrap_or(command);
    let lower = file.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if let Some(s) = lower.strip_suffix(ext) {
            return s.to_string();
        }
    }
    lower
}

pub fn plan(command: &str, args: &[String]) -> Option<InstallPlan> {
    // The common Windows wrapper: `cmd /c npx ...`.
    if stem(command) == "cmd" {
        let [c, runner, rest @ ..] = args else {
            return None;
        };
        if !c.eq_ignore_ascii_case("/c") || stem(runner) == "cmd" {
            return None;
        }
        return plan(runner, rest);
    }
    match stem(command).as_str() {
        "uvx" => uvx(command, args),
        "npx" => npx(command, args),
        _ => None,
    }
}

fn uvx(runner: &str, args: &[String]) -> Option<InstallPlan> {
    let mut from: Option<String> = None;
    let mut flags: Vec<String> = Vec::new();
    let mut it = args.iter();
    let token = loop {
        let a = it.next()?;
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        match flag {
            "--from" => from = Some(inline.or_else(|| it.next().cloned())?),
            "--with" => flags.extend(["--with".into(), inline.or_else(|| it.next().cloned())?]),
            "--python" | "-p" => {
                flags.extend(["--python".into(), inline.or_else(|| it.next().cloned())?]);
            }
            "-q" | "--quiet" => {}
            f if f.starts_with('-') => return None,
            _ => break a.clone(),
        }
    };
    let (package, name) = match from {
        Some(spec) => {
            if !is_word(&token) {
                return None;
            }
            (spec, token)
        }
        None => {
            // `name`, `name[extra]`, `name@1.2.3`, `name@latest`.
            let (req, version) = match token.split_once('@') {
                Some((r, v)) => (r, Some(v)),
                None => (token.as_str(), None),
            };
            let name = match req.split_once('[') {
                Some((n, extras)) if extras.ends_with(']') => n,
                Some(_) => return None,
                None => req,
            };
            if !is_word(name) || name.ends_with(".py") {
                return None;
            }
            let package = match version {
                None | Some("latest") => req.to_string(),
                Some(v) if is_word(v) => format!("{req}=={v}"),
                Some(_) => return None,
            };
            (package, name.to_string())
        }
    };
    Some(InstallPlan {
        manager: PackageManager::Uv,
        package,
        name,
        flags,
        server_args: it.cloned().collect(),
        runner: runner.to_string(),
    })
}

fn npx(runner: &str, args: &[String]) -> Option<InstallPlan> {
    let mut it = args.iter();
    let spec = loop {
        let a = it.next()?;
        match a.as_str() {
            "-y" | "--yes" | "-q" | "--quiet" => {}
            f if f.starts_with('-') => return None,
            _ => break a.clone(),
        }
    };
    // Registry packages only: `name`, `@scope/name`, each optionally `@version`.
    let at = spec
        .char_indices()
        .skip(1)
        .find(|(_, c)| *c == '@')
        .map(|(i, _)| i);
    let (name, version) = match at {
        Some(i) => (&spec[..i], Some(&spec[i + 1..])),
        None => (spec.as_str(), None),
    };
    let valid_name = match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(s, n)| is_word(s) && is_word(n)),
        None => is_word(name),
    };
    if !valid_name || version.is_some_and(|v| !is_word(v)) {
        return None;
    }
    Some(InstallPlan {
        manager: PackageManager::Npm,
        name: name.to_string(),
        package: spec.clone(),
        flags: vec![],
        server_args: it.cloned().collect(),
        runner: runner.to_string(),
    })
}

/// A bare name or version: no paths, URLs or shell characters.
fn is_word(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(['-', '.'])
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(command: &str, args: &[&str]) -> Option<InstallPlan> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        plan(command, &args)
    }

    #[test]
    fn uvx_forms() {
        let p = run("uvx", &["foxmcp", "--stdio"]).unwrap();
        assert_eq!((p.package.as_str(), p.name.as_str()), ("foxmcp", "foxmcp"));
        assert_eq!(p.server_args, ["--stdio"]);

        let p = run(r"C:\bin\uvx.exe", &["srv[all]@1.2.0"]).unwrap();
        assert_eq!(
            (p.package.as_str(), p.name.as_str()),
            ("srv[all]==1.2.0", "srv")
        );
        assert_eq!(run("uvx", &["srv@latest"]).unwrap().package, "srv");

        let p = run(
            "uvx",
            &[
                "--python=3.12",
                "--from",
                "git+https://h/r",
                "--with",
                "x",
                "cmd",
                "--a",
            ],
        )
        .unwrap();
        assert_eq!(
            (p.package.as_str(), p.name.as_str()),
            ("git+https://h/r", "cmd")
        );
        assert_eq!(p.flags, ["--python", "3.12", "--with", "x"]);
        assert_eq!(p.server_args, ["--a"]);
    }

    #[test]
    fn npx_forms() {
        let p = run("npx.cmd", &["-y", "@scope/pkg@latest", "--port", "1"]).unwrap();
        assert_eq!(
            (p.package.as_str(), p.name.as_str()),
            ("@scope/pkg@latest", "@scope/pkg")
        );
        assert_eq!(p.server_args, ["--port", "1"]);
        let p = run("cmd", &["/C", "npx", "-y", "pkg"]).unwrap();
        assert_eq!((p.runner.as_str(), p.name.as_str()), ("npx", "pkg"));
    }

    #[test]
    fn unsure_means_no_button() {
        for (c, a) in [
            ("node", vec!["server.js"]),
            ("uvx", vec![]),
            ("uvx", vec!["--index-url", "u", "pkg"]),
            ("uvx", vec!["script.py"]),
            ("uvx", vec!["./local"]),
            ("npx", vec!["-p", "a", "b"]),
            ("npx", vec!["github:user/repo"]),
            ("npx", vec!["./local"]),
            ("npx", vec!["pkg@^1.0 & calc"]),
            ("cmd", vec!["/c", "echo"]),
        ] {
            assert_eq!(run(c, &a), None, "{c} {a:?}");
        }
    }
}
