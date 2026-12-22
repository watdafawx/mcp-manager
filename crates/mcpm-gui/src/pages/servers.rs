//! Servers page: library list with exposure badges, detail/edit pane, add form.

use eframe::egui::{self, RichText, Ui};
use mcpm_core::install::plan;
use mcpm_core::model::{InstanceMode, PackageManager, Transport};

use crate::app::App;
use crate::form::{Kind, ServerForm};
use crate::model::{RunState, ServerRow, format_time};
use crate::state::{TestState, ToolsState, exposed_to, toggle_exposure};
use crate::theme::{self, Palette};
use crate::worker::Job;

#[derive(Default)]
pub struct State {
    pub selected: Option<String>,
    /// Add-server pane is open with this form.
    pub adding: Option<ServerForm>,
    form: Option<ServerForm>,
    pristine: Option<ServerForm>,
    /// (server id, `servers_rev`) the form was last synced from.
    form_for: Option<(String, u64)>,
    /// Scratch text of the add form's paste box.
    paste: String,
    reveal: bool,
    reveal_applied: bool,
    confirm_remove: bool,
    tools_filter: String,
}

pub fn show(app: &mut App, ui: &mut Ui, pal: &Palette) {
    let open_detail = app.servers.adding.is_some()
        || app
            .servers
            .selected
            .as_ref()
            .is_some_and(|id| app.data.server(id).is_some());
    if !open_detail && app.servers.selected.is_some() {
        app.servers.selected = None; // the server vanished
    }
    if open_detail {
        // Fixed width: a panel that grows mid-frame draws over the list.
        egui::Panel::right("server_detail")
            .exact_size(440.0)
            .resizable(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(14, 6))
                            .show(ui, |ui| {
                                // Content never widens the panel (it would cover the list).
                                ui.set_max_width(ui.available_width());
                                if app.servers.adding.is_some() {
                                    add_pane(app, ui);
                                } else {
                                    edit_pane(app, ui, pal);
                                }
                            });
                    });
            });
    }
    list(app, ui, pal);
}

fn transport_summary(t: &Transport) -> String {
    let s = match t {
        Transport::Stdio { command, args, .. } => {
            let exe = command.rsplit(['\\', '/']).next().unwrap_or(command);
            match args.first() {
                Some(a) => format!("stdio · {exe} {a}"),
                None => format!("stdio · {exe}"),
            }
        }
        Transport::Http { url, .. } => format!(
            "http · {}",
            url.trim_start_matches("https://")
                .trim_start_matches("http://")
        ),
    };
    if s.chars().count() > 56 {
        let cut: String = s.chars().take(55).collect();
        format!("{cut}…")
    } else {
        s
    }
}

fn list(app: &mut App, ui: &mut Ui, pal: &Palette) {
    let mut jobs: Vec<Job> = vec![];
    let mut select: Option<String> = None;
    let mut add = false;
    ui.horizontal(|ui| {
        ui.heading("Servers");
        theme::right(ui, |ui| {
            if ui.button("+ Add server").clicked() {
                add = true;
            }
            if ui.button("Refresh").clicked() {
                jobs.push(Job::Refresh);
            }
        });
    });
    ui.label(
        RichText::new("Click a harness badge to expose or hide a server there. Lit = visible to that harness.")
            .small()
            .color(pal.muted),
    );
    ui.add_space(4.0);

    let rows = app.data.servers.clone();
    let badges = app.data.badge_harnesses();
    let all_ids: Vec<String> = badges.iter().map(|(id, _)| id.clone()).collect();
    if rows.is_empty() && app.data.status.is_none() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Connecting to the daemon…").color(pal.muted))
        });
    } else if rows.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No servers yet").heading());
            ui.label(
                RichText::new("Take over a harness on the Harnesses page to import its servers, or add one by hand.")
                    .color(pal.muted),
            );
        });
    }
    let mut toasts: Vec<String> = vec![];
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in &rows {
                let selected = app.servers.selected.as_deref() == Some(row.cfg.id.as_str());
                let fill = if selected {
                    ui.visuals().selection.bg_fill.gamma_multiply(0.3)
                } else {
                    ui.visuals().faint_bg_color
                };
                egui::Frame::group(ui.style()).fill(fill).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    server_row(
                        ui,
                        pal,
                        row,
                        selected,
                        &badges,
                        &all_ids,
                        &mut jobs,
                        &mut select,
                        &mut toasts,
                    );
                });
            }
        });
    for t in toasts {
        app.error(t);
    }
    if let Some(id) = select {
        app.servers.adding = None;
        app.servers.selected = Some(id);
    }
    if add {
        app.servers.selected = None;
        app.servers.adding = Some(ServerForm::default());
    }
    for j in jobs {
        app.send(j);
    }
}

#[allow(clippy::too_many_arguments)]
fn server_row(
    ui: &mut Ui,
    pal: &Palette,
    row: &ServerRow,
    selected: bool,
    badges: &[(String, String)],
    all_ids: &[String],
    jobs: &mut Vec<Job>,
    select: &mut Option<String>,
    toasts: &mut Vec<String>,
) {
    let cfg = &row.cfg;
    ui.horizontal(|ui| {
        let dot = state_icon(ui, pal, shown_state(row));
        match &row.last_error {
            Some(e) if matches!(row.state, RunState::Error | RunState::Failed) => {
                dot.on_hover_text(e)
            }
            _ => dot.on_hover_text(row.state.label()),
        };
        if ui
            .selectable_label(selected, RichText::new(&cfg.name).strong())
            .clicked()
        {
            *select = Some(cfg.id.clone());
        }
        let summary = transport_summary(&cfg.transport);
        theme::right(ui, |ui| {
            if theme::switch(ui, cfg.enabled)
                .on_hover_text(if cfg.enabled { "Disable" } else { "Enable" })
                .clicked()
            {
                jobs.push(Job::SetEnabled {
                    id: cfg.id.clone(),
                    on: !cfg.enabled,
                });
            }
            let failed = row.state == RunState::Failed;
            if ui
                .add_enabled(
                    cfg.enabled,
                    egui::Button::new(if failed { "Retry" } else { "Restart" }).small(),
                )
                .on_hover_text(if failed {
                    "Stopped after repeated failed starts. Try starting it again."
                } else {
                    "Restart the server"
                })
                .clicked()
            {
                jobs.push(Job::Restart(cfg.id.clone()));
            }
            let tools = match row.state {
                _ if row.installing => "installing…".to_string(),
                RunState::Starting => format!("starting… {}s", row.starting_secs),
                RunState::Running => format!("{} tools", row.tool_count),
                _ if row.tool_count > 0 => format!("{} tools", row.tool_count),
                _ => row.state.label().to_string(),
            };
            ui.label(RichText::new(tools).small().color(pal.muted));
            // Whatever room is left, left-aligned and cut short so it never runs under the buttons.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&summary).small().color(pal.muted)).truncate(),
                )
                .on_hover_text(&summary);
            });
        });
    });
    if row.state == RunState::Starting {
        let note = starting_note(row);
        ui.add(egui::Label::new(RichText::new(&note).small().color(pal.warn)).truncate())
            .on_hover_text(&note);
    }
    ui.horizontal_wrapped(|ui| {
        if badges.is_empty() {
            ui.label(RichText::new("no harness detected").small().color(pal.muted));
        }
        for (hid, label) in badges {
            let on = exposed_to(cfg, hid);
            if theme::badge(ui, label, on).clicked() {
                match toggle_exposure(&cfg.harnesses, all_ids, hid) {
                    Some(h) => {
                        let mut c = cfg.clone();
                        c.harnesses = h;
                        jobs.push(Job::Save { editing: true, cfg: Box::new(c) });
                    }
                    None => toasts.push(format!(
                        "{} must stay visible to at least one harness. Disable it with the switch instead.",
                        cfg.name
                    )),
                }
            }
        }
    });
}

/// An install looks like a start: it gets the spinner too.
fn shown_state(row: &ServerRow) -> RunState {
    if row.installing {
        RunState::Starting
    } else {
        row.state
    }
}

/// What the install button says and why, or `None` when this server has nothing to install.
fn install_offer(row: &ServerRow) -> Option<(&'static str, String)> {
    if let Some(i) = row.cfg.installed() {
        let by = match i.manager {
            PackageManager::Uv => "uv",
            PackageManager::Npm => "npm",
        };
        return Some(("Update", format!("Installed with {by}: {}", i.package)));
    }
    let Transport::Stdio { command, args, .. } = &row.cfg.transport else {
        return None;
    };
    let p = plan(command, args)?;
    let runner = match p.manager {
        PackageManager::Uv => "uvx",
        PackageManager::Npm => "npx",
    };
    Some((
        "Install locally",
        format!(
            "Install {} once and run it directly instead of through {runner}.",
            p.package
        ),
    ))
}

/// Returns true when the button was clicked.
fn install_section(ui: &mut Ui, pal: &Palette, row: &ServerRow, dirty: bool) -> bool {
    let Some((label, note)) = install_offer(row) else {
        return false;
    };
    ui.add_space(6.0);
    let mut clicked = false;
    if row.installing {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("installing… this can take a few minutes");
        });
    } else {
        clicked = ui
            .add_enabled(row.cfg.enabled && !dirty, egui::Button::new(label))
            .on_disabled_hover_text(if dirty {
                "Save or revert your changes first"
            } else {
                "Enable the server first"
            })
            .clicked();
    }
    ui.label(RichText::new(note).small().color(pal.muted));
    clicked
}

/// Status dot, or a spinner while the server starts.
fn state_icon(ui: &mut Ui, pal: &Palette, state: RunState) -> egui::Response {
    if state == RunState::Starting {
        ui.add(egui::Spinner::new().size(12.0).color(pal.warn))
    } else {
        theme::dot(ui, pal.run_state(state))
    }
}

/// What a starting server is doing: its latest output, else why it may take a while.
fn starting_note(row: &ServerRow) -> String {
    match (&row.progress, &row.cfg.transport) {
        (Some(line), _) => line.clone(),
        (None, Transport::Stdio { .. }) => {
            "Waiting for the server. A first run may be downloading packages.".to_string()
        }
        (None, Transport::Http { .. }) => "Waiting for the server to answer.".to_string(),
    }
}

// ---------- detail: edit ----------

fn edit_pane(app: &mut App, ui: &mut Ui, pal: &Palette) {
    let Some(id) = app.servers.selected.clone() else {
        return;
    };
    let Some(row) = app.data.server(&id).cloned() else {
        return;
    };
    let rev = app.data.servers_rev;
    let st = &mut app.servers;

    // Sync the form with the server: switching servers resets it, new data replaces it unless
    // the user is mid-edit.
    let switched = st.form_for.as_ref().map(|(i, _)| i) != Some(&id);
    let dirty = st.form.is_some() && st.form != st.pristine;
    let stale = st.form_for.as_ref().is_some_and(|(_, r)| *r != rev);
    if switched || (stale && !dirty) || st.form.is_none() {
        let f = ServerForm::from_config(&row.cfg);
        st.form = Some(f.clone());
        st.pristine = Some(f);
        st.reveal_applied = false;
        if switched {
            st.reveal = false;
            st.confirm_remove = false;
            st.tools_filter.clear();
        }
    }
    st.form_for = Some((id.clone(), rev));
    if st.reveal
        && !st.reveal_applied
        && let Some(r) = app.data.revealed.get(&id)
    {
        for f in [st.form.as_mut(), st.pristine.as_mut()]
            .into_iter()
            .flatten()
        {
            f.load_transport(&r.transport);
        }
        st.reveal_applied = true;
    }

    let mut jobs: Vec<Job> = vec![];
    let mut errors: Vec<String> = vec![];
    let mut loading_tools = false;

    ui.horizontal(|ui| {
        state_icon(ui, pal, shown_state(&row));
        ui.label(RichText::new(&row.cfg.name).heading());
        theme::right(ui, |ui| {
            if ui.small_button("×").on_hover_text("Close").clicked() {
                st.selected = None;
            }
        });
    });
    ui.label(
        RichText::new(format!(
            "{} · {} · {} tool{} · {} active session{}",
            row.cfg.id,
            row.state.label(),
            row.tool_count,
            if row.tool_count == 1 { "" } else { "s" },
            row.active_sessions,
            if row.active_sessions == 1 { "" } else { "s" },
        ))
        .small()
        .color(pal.muted),
    );
    if row.state == RunState::Starting {
        ui.label(
            RichText::new(format!(
                "Starting for {}s: {}",
                row.starting_secs,
                starting_note(&row)
            ))
            .small()
            .color(pal.warn),
        );
    }
    if let Some(e) = &row.last_error {
        ui.label(RichText::new(e).small().color(pal.err));
    }
    if let Some(o) = &row.cfg.origin {
        ui.label(
            RichText::new(format!("imported from {} ({})", o.harness, o.entry))
                .small()
                .color(pal.muted),
        );
    }
    ui.add_space(6.0);

    let Some(form) = st.form.as_mut() else { return };
    form_fields(ui, form, true, st.reveal);

    // secrets
    ui.add_space(4.0);
    let mut reveal = st.reveal;
    let secrets_exist = !form.env.is_empty()
        || !form.headers.is_empty()
        || !form.bearer.is_empty()
        || form.args.contains('=');
    if secrets_exist
        && ui
            .checkbox(&mut reveal, "Reveal secrets")
            .on_hover_text("Fetches the real env/header values from the daemon. Masked values (••••) are kept as they are on save.")
            .changed()
    {
        if reveal {
            jobs.push(Job::Reveal(id.clone()));
            st.reveal_applied = false;
        } else {
            for f in [st.form.as_mut(), st.pristine.as_mut()].into_iter().flatten() {
                f.load_transport(&row.cfg.transport);
            }
        }
        st.reveal = reveal;
    }

    let install = install_section(ui, pal, &row, st.form != st.pristine);
    if install {
        jobs.push(Job::Install(id.clone()));
    }

    // pinned tools
    let Some(form) = st.form.as_mut() else { return };
    theme::section(ui, "Pinned tools");
    ui.label(
        RichText::new(
            "Pinned tools are exposed directly as <server>__<tool>, besides the mcpm_* meta-tools.",
        )
        .small()
        .color(pal.muted),
    );
    let mut all = form.pinned.iter().any(|p| p == mcpm_core::model::PIN_ALL);
    if ui
        .checkbox(&mut all, "Expose all tools directly")
        .on_hover_text(
            "Every tool of this server shows up as <server>__<tool>, including tools added later.",
        )
        .changed()
    {
        if all {
            form.pinned = vec![mcpm_core::model::PIN_ALL.to_string()];
        } else {
            form.pinned.clear();
        }
    }
    // Individual picks are moot while everything is exposed: hide the picker.
    let tools = app.data.tools.get(&id).cloned().filter(|_| !all);
    match tools {
        None if all => {}
        None => {
            if ui.button("Load tools (starts the server)").clicked() {
                loading_tools = true;
            }
            pinned_leftovers(ui, form, &[]);
        }
        Some(ToolsState::Loading) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("starting the server…");
            });
        }
        Some(ToolsState::Failed(e)) => {
            ui.label(RichText::new(e).small().color(pal.err));
            if ui.button("Retry").clicked() {
                loading_tools = true;
            }
        }
        Some(ToolsState::Ready(list)) => {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.tools_filter)
                        .hint_text("filter tools")
                        .desired_width(180.0),
                );
                ui.label(
                    RichText::new(format!(
                        "{} tools · {} pinned",
                        list.len(),
                        form.pinned.len()
                    ))
                    .small()
                    .color(pal.muted),
                );
                if ui.small_button("Reload").clicked() {
                    loading_tools = true;
                }
            });
            let q = st.tools_filter.to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("tool_picker")
                .show(ui, |ui| {
                    for t in list
                        .iter()
                        .filter(|t| q.is_empty() || t.name.to_lowercase().contains(&q))
                    {
                        let mut on = form.pinned.contains(&t.name);
                        let r = ui.checkbox(&mut on, &t.name);
                        let r = if t.description.is_empty() {
                            r
                        } else {
                            r.on_hover_text(&t.description)
                        };
                        if r.changed() {
                            if on {
                                form.pinned.push(t.name.clone());
                            } else {
                                form.pinned.retain(|p| p != &t.name);
                            }
                        }
                    }
                });
            pinned_leftovers(
                ui,
                form,
                &list.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            );
        }
    }
    if loading_tools {
        app.data.tools.insert(id.clone(), ToolsState::Loading);
        jobs.push(Job::LoadTools(id.clone()));
    }

    if install && let Some(r) = app.data.servers.iter_mut().find(|r| r.cfg.id == id) {
        r.installing = true; // shown at once; the next poll confirms it
    }

    // actions
    let st = &mut app.servers;
    ui.add_space(8.0);
    ui.separator();
    let dirty = st.form != st.pristine;
    ui.horizontal(|ui| {
        if ui.add_enabled(dirty, egui::Button::new("Save")).clicked()
            && let Some(form) = &st.form
        {
            match form.to_config() {
                Ok(mut cfg) => {
                    // Exposure, enable switch and origin are edited elsewhere: keep the live values.
                    cfg.harnesses = row.cfg.harnesses.clone();
                    cfg.enabled = row.cfg.enabled;
                    cfg.origin = row.cfg.origin.clone();
                    jobs.push(Job::Save {
                        editing: true,
                        cfg: Box::new(cfg),
                    });
                    st.pristine = st.form.clone();
                    st.reveal = false;
                    app.data.revealed.remove(&id);
                }
                Err(e) => errors.push(e),
            }
        }
        if ui.add_enabled(dirty, egui::Button::new("Revert")).clicked() {
            st.form = st.pristine.clone();
        }
        if let Some(form) = &st.form {
            test_button(ui, &id, form, &mut app.data.test, &mut jobs, &mut errors);
        }
        theme::right(ui, |ui| {
            if st.confirm_remove {
                if theme::danger_button(ui, pal, "Really remove").clicked() {
                    jobs.push(Job::Remove(id.clone()));
                    st.confirm_remove = false;
                    st.selected = None;
                }
                if ui.button("Keep").clicked() {
                    st.confirm_remove = false;
                }
            } else if ui.button("Remove…").clicked() {
                st.confirm_remove = true;
            }
        });
    });
    test_result(ui, pal, &id, &app.data.test);

    // recent calls
    theme::section(ui, "Recent calls");
    let calls: Vec<_> = app
        .data
        .calls
        .iter()
        .filter(|c| c.server_id == id)
        .take(10)
        .collect();
    if calls.is_empty() {
        ui.label(RichText::new("none yet").small().color(pal.muted));
    } else {
        egui::Grid::new("recent_calls")
            .num_columns(4)
            .spacing([10.0, 3.0])
            .show(ui, |ui| {
                for c in calls {
                    let when = format_time(c.timestamp);
                    ui.label(
                        RichText::new(when.get(11..).unwrap_or(&when))
                            .monospace()
                            .small()
                            .color(pal.muted),
                    );
                    ui.label(RichText::new(&c.tool).small());
                    let r = ui.label(
                        RichText::new(if c.ok { "ok" } else { "failed" })
                            .small()
                            .color(if c.ok { pal.ok } else { pal.err }),
                    );
                    if let Some(e) = &c.error {
                        r.on_hover_text(e);
                    }
                    ui.label(
                        RichText::new(format!("{} ms", c.duration_ms))
                            .small()
                            .color(pal.muted),
                    );
                    ui.end_row();
                }
            });
    }

    for e in errors {
        app.error(e);
    }
    for j in jobs {
        app.send(j);
    }
}

/// Pinned names the live list does not contain (server down or tool renamed).
fn pinned_leftovers(ui: &mut Ui, form: &mut ServerForm, live: &[String]) {
    let missing: Vec<String> = form
        .pinned
        .iter()
        .filter(|p| !live.contains(p) && p.as_str() != mcpm_core::model::PIN_ALL)
        .cloned()
        .collect();
    for name in missing {
        let mut on = true;
        let note = if live.is_empty() {
            name.clone()
        } else {
            format!("{name}  (not in the live list)")
        };
        if ui.checkbox(&mut on, note).changed() && !on {
            form.pinned.retain(|p| p != &name);
        }
    }
}

// ---------- detail: add ----------

fn add_pane(app: &mut App, ui: &mut Ui) {
    let mut jobs = vec![];
    let mut errors = vec![];
    let mut close = false;
    let mut added: Option<String> = None;
    if let Some(form) = app.servers.adding.as_mut() {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Add server").heading());
            theme::right(ui, |ui| {
                if ui.small_button("×").on_hover_text("Close").clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(6.0);
        paste_box(ui, form, &mut app.servers.paste);
        form_fields(ui, form, false, true);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            test_button(ui, "", form, &mut app.data.test, &mut jobs, &mut errors);
            if ui.button("Add").clicked() {
                match form.to_config() {
                    Ok(cfg) => {
                        added = Some(cfg.id.clone());
                        jobs.push(Job::Save {
                            editing: false,
                            cfg: Box::new(cfg),
                        });
                    }
                    Err(e) => errors.push(e),
                }
            }
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
        test_result(ui, &Palette::of(ui), "", &app.data.test);
    }
    if let Some(id) = added {
        app.servers.adding = None;
        app.servers.selected = Some(id);
    } else if close {
        app.servers.adding = None;
    }
    for e in errors {
        app.error(e);
    }
    for j in jobs {
        app.send(j);
    }
}

// ---------- paste + test ----------

/// A box that takes whatever was copied from a server's connection panel, a JSON snippet or a
/// curl line, and fills the form from it.
fn paste_box(ui: &mut Ui, form: &mut ServerForm, paste: &mut String) {
    let r = ui.add(
        egui::TextEdit::multiline(paste)
            .hint_text("Paste a URL + token, or a JSON / curl snippet, to fill the form")
            .desired_rows(2)
            .desired_width(f32::INFINITY),
    );
    if r.changed() && !paste.trim().is_empty() {
        if form.fill_from_paste(paste) {
            paste.clear();
        } else {
            r.on_hover_text("No http(s) URL or command found in that text.");
        }
    }
    ui.add_space(6.0);
}

/// "Test connection": connects once with the form as it is (nothing is saved) and reports.
/// `key` is the server id being edited, `""` for the add form.
fn test_button(
    ui: &mut Ui,
    key: &str,
    form: &ServerForm,
    test: &mut Option<(String, TestState)>,
    jobs: &mut Vec<Job>,
    errors: &mut Vec<String>,
) {
    let running = matches!(test, Some((k, TestState::Running)) if k == key);
    if ui
        .add_enabled(!running, egui::Button::new("Test connection"))
        .on_hover_text("Connects once with these settings and lists the tools. Nothing is saved.")
        .clicked()
    {
        // An id is not needed to try a config out.
        let mut form = form.clone();
        if form.id.trim().is_empty() {
            form.id = "test".into();
        }
        match form.to_config() {
            Ok(cfg) => {
                *test = Some((key.to_string(), TestState::Running));
                jobs.push(Job::TestConnection {
                    key: key.to_string(),
                    cfg: Box::new(cfg),
                });
            }
            Err(e) => errors.push(e),
        }
    }
}

fn test_result(ui: &mut Ui, pal: &Palette, key: &str, test: &Option<(String, TestState)>) {
    let Some((k, state)) = test else { return };
    if k != key {
        return;
    }
    ui.add_space(4.0);
    match state {
        TestState::Running => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("connecting…");
            });
        }
        TestState::Ok { tools, names, ms } => {
            let more = if *tools > names.len() { ", …" } else { "" };
            ui.label(
                RichText::new(format!(
                    "Connected in {ms} ms · {tools} tool{}{}",
                    if *tools == 1 { "" } else { "s" },
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(": {}{more}", names.join(", "))
                    }
                ))
                .color(pal.ok),
            );
        }
        TestState::Failed(e) => {
            ui.label(RichText::new(format!("Failed: {e}")).color(pal.err));
        }
    }
}

// ---------- shared form ----------

fn form_fields(ui: &mut Ui, form: &mut ServerForm, editing: bool, secrets_visible: bool) {
    // Fixed label column + fields sized to what is left. (An egui Grid with infinite-width
    // fields grows a little every frame and pushes the side panel over the server list.)
    ui.spacing_mut().item_spacing.y = 6.0;
    if editing {
        form_row(ui, "ID", |ui| {
            ui.label(RichText::new(&form.id).monospace());
        });
    } else {
        form_row(ui, "ID", |ui| {
            fill(
                ui,
                egui::TextEdit::singleline(&mut form.id).hint_text("e.g. playwright"),
            );
        });
    }
    form_row(ui, "Name", |ui| {
        fill(
            ui,
            egui::TextEdit::singleline(&mut form.name).hint_text("shown in the list"),
        );
    });
    form_row(ui, "Transport", |ui| {
        if editing {
            ui.label(match form.kind {
                Kind::Stdio => "stdio (child process)",
                Kind::Http => "Streamable HTTP",
            });
        } else {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut form.kind, Kind::Stdio, "stdio");
                ui.selectable_value(&mut form.kind, Kind::Http, "HTTP");
            });
        }
    });
    match form.kind {
        Kind::Stdio => {
            form_row(ui, "Command", |ui| {
                fill(
                    ui,
                    egui::TextEdit::singleline(&mut form.command).hint_text("npx"),
                );
            });
            form_row(ui, "Arguments", |ui| {
                fill(
                    ui,
                    egui::TextEdit::multiline(&mut form.args)
                        .hint_text("one per line")
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(3),
                );
            });
            form_row(ui, "Working dir", |ui| {
                fill(
                    ui,
                    egui::TextEdit::singleline(&mut form.cwd).hint_text("optional"),
                );
            });
        }
        Kind::Http => {
            form_row(ui, "URL", |ui| {
                fill(
                    ui,
                    egui::TextEdit::singleline(&mut form.url).hint_text("https://host/mcp"),
                );
            });
            form_row(ui, "Bearer token", |ui| {
                fill(
                    ui,
                    egui::TextEdit::singleline(&mut form.bearer)
                        .password(true)
                        .hint_text("optional"),
                )
                .on_hover_text(
                    "Sent as `Authorization: Bearer <token>`. Paste the bare token or the whole header line.",
                );
            });
        }
    }
    form_row(ui, "Start timeout", |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut form.start_timeout)
                    .hint_text("30")
                    .desired_width(60.0),
            )
            .on_hover_text(
                "Seconds the server may take to answer initialize and tools/list. Empty = 30.",
            );
            ui.label("seconds");
        });
    });
    form_row(ui, "Unload idle", |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut form.idle_timeout)
                    .hint_text("15")
                    .desired_width(60.0),
            )
            .on_hover_text(
                "Stop the server after this many minutes without a call. Empty = 15, 0 = never. It starts again on the next call; its tools stay listed.",
            );
            ui.label("minutes");
        });
    });
    form_row(ui, "Mode", |ui| {
        egui::ComboBox::from_id_salt("mode")
            .selected_text(match form.mode {
                InstanceMode::Shared => "Shared · one child for everyone",
                InstanceMode::Session => "Session · one child per session",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut form.mode,
                    InstanceMode::Shared,
                    "Shared · one child for everyone",
                );
                ui.selectable_value(
                    &mut form.mode,
                    InstanceMode::Session,
                    "Session · one child per session",
                );
            });
    });
    ui.add_space(4.0);
    match form.kind {
        Kind::Stdio => kv_table(
            ui,
            "Environment",
            "env",
            &mut form.env,
            "NAME",
            "value",
            secrets_visible,
        ),
        Kind::Http => kv_table(
            ui,
            "Headers",
            "headers",
            &mut form.headers,
            "Header",
            "value",
            secrets_visible,
        ),
    }
}

/// One labelled form row: fixed label column, content gets the remaining width.
fn form_row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    const LABEL_W: f32 = 96.0;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(LABEL_W, 22.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                // Always take the full column so every field starts at the same x.
                ui.set_min_width(LABEL_W);
                ui.add(egui::Label::new(label).truncate());
            },
        );
        let w = ui.available_width();
        ui.vertical(|ui| {
            ui.set_width(w);
            add(ui);
        });
    });
}

/// Adds a text field exactly as wide as the space left in the row.
fn fill(ui: &mut Ui, edit: egui::TextEdit<'_>) -> egui::Response {
    let w = ui.available_width();
    ui.add(edit.desired_width(w))
}

fn kv_table(
    ui: &mut Ui,
    title: &str,
    salt: &str,
    rows: &mut Vec<(String, String)>,
    kh: &str,
    vh: &str,
    _reveal: bool,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).strong());
        if ui.small_button("+").on_hover_text("Add a row").clicked() {
            rows.push((String::new(), String::new()));
        }
    });
    // Measured once: re-reading it per row lets every row creep a little wider.
    let total = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let button = 24.0;
    let h = ui.spacing().interact_size.y.max(22.0);
    let key_w = ((total - button - 2.0 * gap) * 0.4).clamp(60.0, 220.0);
    let val_w = (total - key_w - button - 2.0 * gap).max(40.0);
    let mut remove = None;
    for (i, (k, v)) in rows.iter_mut().enumerate() {
        ui.push_id((salt, i), |ui| {
            let (row, _) = ui.allocate_exact_size(egui::vec2(total, h), egui::Sense::hover());
            let at = |x: f32, w: f32| {
                egui::Rect::from_min_size(egui::pos2(row.left() + x, row.top()), egui::vec2(w, h))
            };
            ui.put(at(0.0, key_w), egui::TextEdit::singleline(k).hint_text(kh))
                .on_hover_text(k.as_str());
            ui.put(
                at(key_w + gap, val_w),
                egui::TextEdit::singleline(v).hint_text(vh),
            );
            if ui
                .put(at(total - button, button), egui::Button::new("×").small())
                .clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        rows.remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_is_offered_for_uvx_and_update_after_it() {
        let row = |v: serde_json::Value| ServerRow::from_value(&v).unwrap();
        let uvx = row(serde_json::json!({
            "id": "a", "name": "a",
            "transport": {"type": "stdio", "command": "uvx", "args": ["foxmcp", "--stdio"]}
        }));
        assert_eq!(install_offer(&uvx).unwrap().0, "Install locally");
        let done = row(serde_json::json!({
            "id": "a", "name": "a",
            "transport": {"type": "stdio", "command": "foxmcp.exe", "args": ["--stdio"]},
            "install": {"manager": "uv", "package": "foxmcp", "command": "foxmcp.exe"}
        }));
        assert_eq!(install_offer(&done).unwrap().0, "Update");
        let other = row(serde_json::json!({
            "id": "a", "name": "a",
            "transport": {"type": "stdio", "command": "node", "args": ["x.js"]}
        }));
        assert_eq!(install_offer(&other), None);
    }

    #[test]
    fn summaries_are_short() {
        let t = Transport::Stdio {
            command: r"C:\Program Files\nodejs\npx.cmd".into(),
            args: vec!["-y".into()],
            env: Default::default(),
            cwd: None,
        };
        assert_eq!(transport_summary(&t), "stdio · npx.cmd -y");
        let h = Transport::Http {
            url: format!("https://example.com/{}", "a".repeat(80)),
            headers: Default::default(),
        };
        assert!(transport_summary(&h).chars().count() <= 56);
    }
}
