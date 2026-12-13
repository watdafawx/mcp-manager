//! "Install locally": turns a `uvx` / `npx` server into an installed program, and updates it.
//! The old command is kept unless the installed program answers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use mcpm_core::install::{InstallPlan, plan};
use mcpm_core::model::{Install, PackageManager, ServerConfig, Transport};
use serde_json::{Value, json};

use crate::client::{build_command, recent_output};
use crate::mask;
use crate::pool::Pool;

/// One `uv` / `npm` command may take this long.
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Where and how the package manager runs: next to the runner, with the server's environment.
struct Shell<'a> {
    program: String,
    env: &'a BTreeMap<String, String>,
    cwd: Option<&'a str>,
}

impl<'a> Shell<'a> {
    /// `uv` next to `uvx`, `npm` next to `npx`; plain names are looked up on PATH.
    fn new(
        runner: &str,
        manager: PackageManager,
        env: &'a BTreeMap<String, String>,
        cwd: Option<&'a str>,
    ) -> Self {
        let name = match manager {
            PackageManager::Uv => "uv",
            PackageManager::Npm => "npm",
        };
        let program = if runner.contains(['/', '\\']) {
            Path::new(runner)
                .with_file_name(name)
                .to_string_lossy()
                .into_owned()
        } else {
            name.to_string()
        };
        Self { program, env, cwd }
    }

    /// Runs it and returns its standard output.
    async fn run(&self, args: &[String]) -> Result<String> {
        let what = format!("`{} {}`", self.program, args.join(" "));
        let mut cmd = build_command(&self.program, args, self.env);
        if let Some(cwd) = self.cwd.filter(|c| !c.trim().is_empty()) {
            cmd.current_dir(cwd);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let child = cmd.spawn().with_context(|| format!("cannot run {what}"))?;
        #[cfg(windows)]
        let _job = child
            .raw_handle()
            .and_then(|h| crate::jobobject::KillJob::assign(h).ok());
        let out = tokio::time::timeout(INSTALL_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| anyhow!("{what} took more than {} s", INSTALL_TIMEOUT.as_secs()))??;
        if !out.status.success() {
            let mut text = String::from_utf8_lossy(&out.stderr).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stdout));
            text.push('\n');
            bail!("{what} failed:\n{}", recent_output(&text));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// Installs (or upgrades to the newest allowed version) `package`.
async fn install(
    shell: &Shell<'_>,
    manager: PackageManager,
    package: &str,
    flags: &[String],
    upgrade: bool,
) -> Result<()> {
    let mut args = match manager {
        PackageManager::Uv if upgrade => words(&["tool", "install", "--upgrade"]),
        PackageManager::Uv => words(&["tool", "install"]),
        PackageManager::Npm => words(&["install", "-g"]),
    };
    args.extend(flags.iter().cloned());
    args.push(package.to_string());
    shell.run(&args).await.map(drop)
}

/// The program the installed package provides.
async fn installed_program(shell: &Shell<'_>, plan: &InstallPlan) -> Result<PathBuf> {
    let path = match plan.manager {
        PackageManager::Uv => {
            let dir = shell.run(&words(&["tool", "dir", "--bin"])).await?;
            let exe = if cfg!(windows) { ".exe" } else { "" };
            PathBuf::from(dir).join(format!("{}{exe}", plan.name))
        }
        PackageManager::Npm => {
            let root = shell.run(&words(&["root", "-g"])).await?;
            let manifest = Path::new(&root).join(&plan.name).join("package.json");
            let text = std::fs::read_to_string(&manifest)
                .with_context(|| format!("cannot read {}", manifest.display()))?;
            let bin = bin_name(&plan.name, &serde_json::from_str(&text)?)
                .ok_or_else(|| anyhow!("`{}` does not say which program to run", plan.name))?;
            let prefix = PathBuf::from(shell.run(&words(&["prefix", "-g"])).await?);
            if cfg!(windows) {
                prefix.join(format!("{bin}.cmd"))
            } else {
                prefix.join("bin").join(bin)
            }
        }
    };
    if !path.is_file() {
        bail!(
            "`{}` installed, but {} does not exist",
            plan.package,
            path.display()
        );
    }
    Ok(path)
}

/// The command name `npx <package>` would run, from its `package.json`.
fn bin_name(package: &str, manifest: &Value) -> Option<String> {
    let short = package.rsplit('/').next().unwrap_or(package);
    match manifest.get("bin")? {
        Value::String(_) => Some(short.to_string()),
        Value::Object(map) if map.contains_key(short) => Some(short.to_string()),
        Value::Object(map) if map.len() == 1 => map.keys().next().cloned(),
        _ => None,
    }
}

/// `POST /api/servers/{id}/install`. Error text is safe to show (secrets masked).
pub async fn run(pool: &Pool, id: &str) -> Result<Value> {
    let cfg = pool
        .server(id)
        .ok_or_else(|| anyhow!("Unknown MCP server \"{id}\""))?;
    let secrets = mask::secrets(&cfg);
    run_for(pool, cfg)
        .await
        .map_err(|e| anyhow!(mask::mask_text(&format!("{e:#}"), &secrets)))
}

async fn run_for(pool: &Pool, cfg: ServerConfig) -> Result<Value> {
    let id = cfg.id.clone();
    let Transport::Stdio {
        command,
        args,
        env,
        cwd,
    } = &cfg.transport
    else {
        bail!("Only stdio servers can be installed");
    };
    if !cfg.enabled {
        bail!("Enable the server first: installing tests that it starts");
    }
    let guard = pool.begin_install(&id)?;

    if let Some(record) = cfg.installed() {
        // `command` is the installed program, so the package manager comes from PATH.
        let shell = Shell::new("", record.manager, env, cwd.as_deref());
        guard.hold(); // Windows cannot replace a running program
        let updated = install(&shell, record.manager, &record.package, &record.flags, true).await;
        guard.release();
        updated?;
        let status = pool.restart_server(&id, None, None).await?;
        return Ok(json!({ "updated": true, "server": status }));
    }

    let plan = plan(command, args)
        .ok_or_else(|| anyhow!("This command is not a uvx or npx package that can be installed"))?;
    let shell = Shell::new(&plan.runner, plan.manager, env, cwd.as_deref());
    install(&shell, plan.manager, &plan.package, &plan.flags, false).await?;
    let program = installed_program(&shell, &plan)
        .await?
        .to_string_lossy()
        .into_owned();

    // Toggles made while installing (harness badges, pins) are kept; a new command is not.
    let current = pool
        .server(&id)
        .filter(|c| c.transport == cfg.transport && c.enabled)
        .ok_or_else(|| anyhow!("The server changed while installing, so it was left as it is"))?;
    let mut new = current.clone();
    new.transport = Transport::Stdio {
        command: program.clone(),
        args: plan.server_args.clone(),
        env: env.clone(),
        cwd: cwd.clone(),
    };
    new.install = Some(Install {
        manager: plan.manager,
        package: plan.package.clone(),
        flags: plan.flags.clone(),
        command: program,
    });
    let new = pool.update_server(new)?;

    match pool.restart_server(&id, None, None).await {
        Ok(status) => Ok(json!({ "updated": false, "server": status })),
        Err(e) => {
            if let Some(mut now) = pool.server(&id).filter(|c| c.transport == new.transport) {
                now.transport = cfg.transport.clone();
                now.install = None;
                pool.update_server(now)?;
            }
            bail!("The installed program did not start, so the old command is back. {e:#}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_name_from_the_manifest() {
        let bin = |name, m: Value| bin_name(name, &m);
        assert_eq!(
            bin("@s/srv", json!({"bin": "x.js"})),
            Some("srv".to_string())
        );
        assert_eq!(
            bin("@s/srv", json!({"bin": {"mcp-x": "x.js"}})),
            Some("mcp-x".to_string())
        );
        assert_eq!(
            bin("srv", json!({"bin": {"a": "a.js", "srv": "s.js"}})),
            Some("srv".to_string())
        );
        assert_eq!(bin("srv", json!({"bin": {"a": "a.js", "b": "b.js"}})), None);
        assert_eq!(bin("srv", json!({})), None);
    }

    #[test]
    fn installer_sits_next_to_the_runner() {
        let env = BTreeMap::new();
        let s = Shell::new("uvx", PackageManager::Uv, &env, None);
        assert_eq!(s.program, "uv");
        let s = Shell::new("/opt/node/npx", PackageManager::Npm, &env, None);
        assert_eq!(Path::new(&s.program), Path::new("/opt/node/npm"));
    }
}
