//! Harness registry with explicit profile roots.
use crate::model::Scope;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
/// Supported config serialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Json,
    Jsonc,
    Toml,
}
/// One harness configuration source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessFile {
    pub path: PathBuf,
    pub format: Format,
    pub container: String,
    pub scope: Scope,
    pub entry_style: String,
}
/// Harness definition and its alternative files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessDef {
    pub id: String,
    pub label: String,
    pub files: Vec<HarnessFile>,
}
/// Lists all supported global harness sources without accessing user files.
pub fn registry(home: &Path, appdata: &Path) -> Vec<HarnessDef> {
    let rows = [
        (
            "claude",
            "Claude Code",
            home.join(".claude.json"),
            Format::Json,
            "mcpServers",
        ),
        (
            "claude-desktop",
            "Claude Desktop",
            appdata.join("Claude/claude_desktop_config.json"),
            Format::Json,
            "mcpServers",
        ),
        (
            "codex",
            "Codex",
            home.join(".codex/config.toml"),
            Format::Toml,
            "mcp_servers",
        ),
        (
            "opencode",
            "OpenCode",
            home.join(".config/opencode/opencode.jsonc"),
            Format::Jsonc,
            "mcp",
        ),
        (
            "cursor",
            "Cursor",
            home.join(".cursor/mcp.json"),
            Format::Json,
            "mcpServers",
        ),
        (
            "vscode",
            "VS Code",
            appdata.join("Code/User/mcp.json"),
            Format::Jsonc,
            "servers",
        ),
        (
            "antigravity",
            "Antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
            Format::Json,
            "mcpServers",
        ),
        (
            "gemini-cli",
            "Gemini CLI",
            home.join(".gemini/settings.json"),
            Format::Json,
            "mcpServers",
        ),
        (
            "windsurf",
            "Windsurf",
            home.join(".codeium/windsurf/mcp_config.json"),
            Format::Json,
            "mcpServers",
        ),
    ];
    rows.into_iter()
        .map(|(id, label, path, format, container)| {
            let mut files = vec![HarnessFile {
                path,
                format,
                container: container.into(),
                scope: Scope::Global,
                entry_style: id.into(),
            }];
            if id == "opencode" {
                let mut f = files[0].clone();
                f.path = home.join(".config/opencode/opencode.json");
                files.push(f);
            }
            if id == "antigravity" {
                for p in [
                    ".gemini/antigravity-ide/mcp_config.json",
                    ".gemini/config/mcp_config.json",
                ] {
                    let mut f = files[0].clone();
                    f.path = home.join(p);
                    files.push(f);
                }
                for dir in t3_antigravity_dirs(home) {
                    let mut f = files[0].clone();
                    f.path = dir.join("config/mcp_config.json");
                    files.push(f);
                    let acp_cfg = dir.join("antigravity-acp/mcp_config.json");
                    if acp_cfg.exists() {
                        let mut f = files[0].clone();
                        f.path = acp_cfg;
                        files.push(f);
                    }
                }
            }
            HarnessDef {
                id: id.into(),
                label: label.into(),
                files,
            }
        })
        .collect()
}
/// Lists T3 Code's isolated Antigravity `--gemini-dir` profile directories in sorted order.
fn t3_antigravity_dirs(home: &Path) -> Vec<PathBuf> {
    let root = home.join(".t3/userdata/providers/antigravity");
    let Ok(rd) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut dirs: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}
/// Selects the global config files that takeover and status should manage for a harness.
///
/// Multi-profile harnesses (files in distinct parent directories, like Antigravity standalone +
/// Antigravity under T3 Code) include every profile whose file or parent directory exists.
/// Single-profile format-alternative harnesses (like OpenCode `.jsonc`/`.json`) include only
/// existing files, falling back to the primary file when none exist.
pub fn target_files(h: &HarnessDef) -> Vec<&HarnessFile> {
    let global: Vec<&HarnessFile> = h
        .files
        .iter()
        .filter(|f| f.scope == Scope::Global)
        .collect();
    if global.is_empty() {
        return vec![];
    }
    let first_parent = global[0].path.parent();
    let multi_profile = global.iter().any(|f| f.path.parent() != first_parent);
    let selected: Vec<&HarnessFile> = if multi_profile {
        global
            .iter()
            .copied()
            .filter(|f| f.path.exists() || f.path.parent().is_some_and(|p| p.is_dir()))
            .collect()
    } else {
        global.iter().copied().filter(|f| f.path.exists()).collect()
    };
    if selected.is_empty() {
        vec![global[0]]
    } else {
        selected
    }
}
/// Detects existing config files or an existing harness profile/install directory.
pub fn detected(h: &HarnessDef) -> bool {
    h.files.iter().any(|f| {
        if f.path.exists() {
            return true;
        }
        let profile = match h.id.as_str() {
            "claude" => f.path.parent().map(|p| p.join(".claude")),
            "vscode" => f
                .path
                .parent()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf),
            _ => f.path.parent().map(Path::to_path_buf),
        };
        profile.is_some_and(|p| p.is_dir())
    })
}
/// Lists read-only project config files.
pub fn project_files(project: &Path) -> Vec<HarnessDef> {
    [
        ("claude", ".mcp.json", "mcpServers"),
        ("cursor", ".cursor/mcp.json", "mcpServers"),
        ("vscode", ".vscode/mcp.json", "servers"),
    ]
    .into_iter()
    .map(|(id, p, c)| HarnessDef {
        id: id.into(),
        label: id.into(),
        files: vec![HarnessFile {
            path: project.join(p),
            format: Format::Jsonc,
            container: c.into(),
            scope: Scope::Project,
            entry_style: id.into(),
        }],
    })
    .collect()
}
#[cfg(test)]
mod tests {
    #[test]
    fn registry() {
        let d = tempfile::tempdir().unwrap();
        let r = super::registry(d.path(), d.path());
        assert_eq!(r.len(), 9);
        assert_eq!(
            r.iter()
                .find(|h| h.id == "antigravity")
                .unwrap()
                .files
                .len(),
            3
        );
    }
    #[test]
    fn t3_antigravity_profiles_discovered() {
        let d = tempfile::tempdir().unwrap();
        let p1 = d
            .path()
            .join(".t3/userdata/providers/antigravity/aaa111/config");
        let p2 = d
            .path()
            .join(".t3/userdata/providers/antigravity/bbb222/config");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p1.join("mcp_config.json"), "").unwrap();

        let r = super::registry(d.path(), d.path());
        let ag = r.iter().find(|h| h.id == "antigravity").unwrap();
        assert_eq!(ag.files.len(), 5);
        assert!(super::detected(ag));
        let targets = super::target_files(ag);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].path, p1.join("mcp_config.json"));
        assert_eq!(targets[1].path, p2.join("mcp_config.json"));
    }
}
