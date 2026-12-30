//! The supadog window: health header, workload/session/stuck lists, remotes, actions.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::model::{self, PrimaryView};
use crate::theme::{self, Palette};
use crate::{
    CloseDetail, Refresh, ShowDoctor, ShowHealth, ShowRemotes, ShowSessions, ShowStuck,
    ShowWorkloads,
};

pub struct Main {
    status: Value,
    sessions_doc: Value,
    view: PrimaryView,
    error: Option<String>,
    selected_remote: Option<String>,
    remotes: Vec<String>,
    dry_run_plan: Vec<Value>,
    confirming_live: bool,
    last_action_note: Option<String>,
    auto_refresh: bool,
    focus: FocusHandle,
    stop: Arc<AtomicBool>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for Main {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn mb(bytes: &Value) -> String {
    match bytes.as_f64() {
        Some(b) => format!("{:.0} MB", b / 1_048_576.0),
        None => "-".into(),
    }
}

impl Main {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::apply(window, cx);
        let subscriptions =
            vec![cx.observe_window_appearance(window, |_, window, cx| theme::apply(window, cx))];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let (_cfg, paths) = supadog_core::load_config();
        let remotes = supadog_core::remote::remote_names(&paths);
        let mut this = Self {
            status: json!({}),
            sessions_doc: json!({"sessions": [], "workloads": []}),
            view: PrimaryView::Health,
            error: None,
            selected_remote: None,
            remotes,
            dry_run_plan: Vec::new(),
            confirming_live: false,
            last_action_note: None,
            auto_refresh: true,
            focus,
            stop: Arc::default(),
            _subscriptions: subscriptions,
        };
        this.refresh(cx);
        this.start_polling(cx);
        this
    }

    fn is_remote(&self) -> bool {
        self.selected_remote.is_some()
    }

    /// Fetch off the UI thread: local collection or a read-only remote snapshot.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let remote = self.selected_remote.clone();
        cx.spawn(async move |view, cx| {
            let fetched: Result<(Value, Value), String> = cx
                .background_executor()
                .spawn(async move { fetch_snapshot(remote.as_deref()) })
                .await;
            let _ = view.update(cx, |this, cx| {
                match fetched {
                    Ok((status, sessions)) => {
                        this.status = status;
                        this.sessions_doc = sessions;
                        this.error = None;
                    }
                    Err(message) => {
                        this.error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_polling(&mut self, cx: &mut Context<Self>) {
        let stop = self.stop.clone();
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let mut enabled = false;
                let mut remote: Option<String> = None;
                if view
                    .update(cx, |this, _| {
                        enabled = this.auto_refresh;
                        remote = this.selected_remote.clone();
                    })
                    .is_err()
                {
                    break;
                }
                if !enabled {
                    continue;
                }
                let fetched: Result<(Value, Value), String> = cx
                    .background_executor()
                    .spawn(async move { fetch_snapshot(remote.as_deref()) })
                    .await;
                if view
                    .update(cx, |this, cx| {
                        match fetched {
                            Ok((status, sessions)) => {
                                this.status = status;
                                this.sessions_doc = sessions;
                                this.error = None;
                            }
                            Err(message) => {
                                this.error = Some(message);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn plan_dry_run(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() {
            return;
        }
        cx.spawn(async move |view, cx| {
            let plan: Result<Vec<Value>, String> = cx
                .background_executor()
                .spawn(async move {
                    let (cfg, _paths) = supadog_core::load_config();
                    let (metrics, rows) = supadog_core::collector::collect_metrics();
                    let (level, _reasons) = supadog_core::collector::classify(&metrics, &cfg);
                    let mut logs: Vec<String> = Vec::new();
                    let actions = supadog_core::actions::run_actions(
                        &metrics,
                        &rows,
                        &level,
                        &cfg,
                        true,
                        &mut |m: &str| logs.push(m.to_string()),
                    );
                    Ok(actions)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                match plan {
                    Ok(actions) => {
                        this.dry_run_plan = actions;
                        this.confirming_live = false;
                        this.error = None;
                    }
                    Err(message) => {
                        this.error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_live_actions(&mut self, cx: &mut Context<Self>) {
        if self.is_remote() || !self.confirming_live {
            return;
        }
        self.confirming_live = false;
        cx.spawn(async move |view, cx| {
            let result: Result<usize, String> = cx
                .background_executor()
                .spawn(async move {
                    let code = supadog_core::watchdog::run_check(false, false);
                    if code == 0 {
                        Ok(0usize)
                    } else {
                        Err(format!("check exited with code {code}"))
                    }
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.last_action_note =
                            Some("Live actions ran; see audit log for the record.".into());
                        this.dry_run_plan.clear();
                    }
                    Err(message) => {
                        this.error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show(&mut self, view: PrimaryView, cx: &mut Context<Self>) {
        self.view = view;
        cx.notify();
    }

    // ---- sections -----------------------------------------------------------

    fn header(&self, p: Palette) -> impl IntoElement {
        let level = self.status["level"].as_str().unwrap_or("—").to_string();
        let host = self.status["hostname"]
            .as_str()
            .unwrap_or("this host")
            .to_string();
        let observed = self.status["observed_at"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let reasons: Vec<String> = self.status["reasons"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|r| r.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let mem = &self.status["metrics"]["memory"];
        let procs = &self.status["metrics"]["processes"];
        let load = &self.status["metrics"]["load"];
        let title = if self.is_remote() {
            format!("{host} (remote, read-only)")
        } else {
            host
        };
        v_flex()
            .gap_1()
            .px_4().py_3()
            .bg(p.panel)
            .border_b_1().border_color(p.line)
            .child(h_flex().gap_3().items_center()
                .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(p.level_color(&level)).child(level.clone()))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_sm().text_color(p.muted).child(observed)))
            .when(!reasons.is_empty(), |el| el.child(div().text_sm().text_color(p.warn).child(reasons.join("  ·  "))))
            .child(div().text_sm().text_color(p.muted).child(format!(
                "free {}% · pressure {} · swap {:.1}/{:.1} GB · load/core {} · processes {} (stuck {}, zombie {})",
                mem["free_pct"].as_f64().map(|v| format!("{v:.0}")).unwrap_or_else(|| "-".into()),
                mem["pressure_label"].as_str().unwrap_or("unknown"),
                mem["swap_used_gb"].as_f64().unwrap_or(0.0), mem["swap_total_gb"].as_f64().unwrap_or(0.0),
                load["per_core"], procs["total"], procs["stuck"], procs["zombie"],
            )))
    }

    fn nav(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |this: &Self, view: PrimaryView, label: &'static str, cx: &mut Context<Self>| {
            let active = this.view == view;
            Button::new(SharedString::from(format!("nav-{label}")))
                .small()
                .when(active, |b| b.primary())
                .when(!active, |b| b.ghost())
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)))
        };
        let mut bar = h_flex()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.line)
            .child(item(self, PrimaryView::Health, "Health", cx))
            .child(item(self, PrimaryView::Workloads, "Workloads", cx))
            .child(item(self, PrimaryView::Sessions, "Sessions", cx))
            .child(item(self, PrimaryView::Stuck, "Stuck", cx))
            .child(item(self, PrimaryView::Remotes, "Remotes", cx))
            .child(item(self, PrimaryView::Doctor, "Doctor", cx))
            .child(div().flex_1())
            .child(
                Button::new("refresh")
                    .small()
                    .ghost()
                    .label("Refresh (Cmd-R)")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        if model::actions_enabled(self.is_remote()) {
            bar = bar.child(
                Button::new("dry-run")
                    .small()
                    .label("Dry-run cleanup preview")
                    .on_click(cx.listener(|this, _, _, cx| this.plan_dry_run(cx))),
            );
        }
        bar
    }

    fn list_health(&self, p: Palette) -> impl IntoElement {
        let mem = &self.status["metrics"]["memory"];
        let vm = &mem["vm"];
        let acc = &self.status["accounted"];
        let mut col = v_flex().gap_2().p_4()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Memory"))
            .child(div().text_sm().child(format!(
                "total {} GB · free {}% · pressure {} (level {}) · wired {} GB · compressor {} GB · swap {:.1}/{:.1} GB",
                mem["total_gb"], mem["free_pct"].as_f64().map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into()),
                mem["pressure_label"].as_str().unwrap_or("unknown"), mem["pressure_level"],
                vm["wired_gb"], vm["compressor_gb"],
                mem["swap_used_gb"].as_f64().unwrap_or(0.0), mem["swap_total_gb"].as_f64().unwrap_or(0.0),
            )))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Accounting"))
            .child(div().text_sm().text_color(p.muted).child(format!(
                "total process RSS {} MB · accounted {} MB · unaccounted {} MB · {} workloads — a gap here means a double-count or missed pool.",
                acc["total_process_rss_mb"], acc["accounted_rss_mb"], acc["unaccounted_rss_mb"], acc["workload_count"],
            )));
        if let Some(harnesses) = self.status["harnesses"].as_object() {
            let mut line = v_flex()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Harnesses"));
            for (name, state) in harnesses {
                line = line.child(
                    div()
                        .text_sm()
                        .child(format!("{name}: {}", state.as_str().unwrap_or("?"))),
                );
            }
            col = col.child(line);
        }
        if let Some(warnings) = self.status["warnings"].as_array()
            && !warnings.is_empty()
        {
            let mut line = v_flex().gap_1().child(
                div()
                    .text_color(p.warn)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Warnings"),
            );
            for w in warnings {
                line = line.child(
                    div()
                        .text_sm()
                        .text_color(p.warn)
                        .child(w.as_str().unwrap_or("").to_string()),
                );
            }
            col = col.child(line);
        }
        col
    }

    fn list_workloads(&self, p: Palette) -> impl IntoElement {
        let mut col = v_flex()
            .id("workloads")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Sorted by RSS. Pooled rows are shared servers charged once."),
            );
        let empty = Vec::new();
        let workloads = self.sessions_doc["workloads"].as_array().unwrap_or(&empty);
        if workloads.is_empty() {
            col = col.child(
                div()
                    .text_color(p.muted)
                    .child("No workloads in the current snapshot."),
            );
        }
        for w in workloads {
            let shared = w["shared"].as_bool() == Some(true);
            let mut row = h_flex()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .when(shared, |el| el.bg(p.accent_soft))
                .child(
                    div()
                        .w(px(92.))
                        .truncate()
                        .child(w["kind"].as_str().unwrap_or("?").to_string()),
                )
                .child(
                    div()
                        .w(px(96.))
                        .truncate()
                        .text_color(p.muted)
                        .child(w["harness"].as_str().unwrap_or("-").to_string()),
                )
                .child(div().w(px(84.)).child(model::workload_rss_label(w)))
                .child(
                    div()
                        .w(px(150.))
                        .text_sm()
                        .text_color(p.muted)
                        .child(format!(
                            "{} procs · stuck {} · zombie {} · cpu {}",
                            w["process_count"], w["stuck"], w["zombie"], w["cpu"]
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(w["title"].as_str().unwrap_or("").to_string()),
                );
            if shared {
                row = row.child(div().text_xs().text_color(p.accent).child("shared pool"));
            }
            col = col.child(row);
        }
        col
    }

    fn list_sessions(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let harnesses = ["all", "ao", "t3", "opencode", "claude", "codex"];
        let mut col = v_flex().flex_1().min_h_0().p_3().gap_2();
        let mut filters = h_flex().gap_1();
        // Session filter is local state via nav clicks re-rendering this pane.
        for h in harnesses {
            filters = filters.child(div().text_sm().text_color(p.muted).child(h.to_string()));
        }
        col = col.child(filters);
        let _ = cx;
        let mut list = v_flex()
            .id("sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1();
        let empty = Vec::new();
        let sessions = self.sessions_doc["sessions"].as_array().unwrap_or(&empty);
        if sessions.is_empty() {
            list = list.child(
                div()
                    .text_color(p.muted)
                    .child("No sessions reported by the harnesses."),
            );
        }
        for s in sessions.iter().take(60) {
            list = list.child(
                h_flex()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .child(
                        div()
                            .w(px(84.))
                            .truncate()
                            .child(s["harness"].as_str().unwrap_or("?").to_string()),
                    )
                    .child(
                        div()
                            .w(px(170.))
                            .truncate()
                            .text_sm()
                            .child(model::session_rss_label(s)),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .truncate()
                            .text_color(p.muted)
                            .child(s["state"].as_str().unwrap_or("-").to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(s["title"].as_str().unwrap_or("").to_string()),
                    ),
            );
        }
        col.child(list)
    }

    fn list_stuck(&self, p: Palette) -> impl IntoElement {
        let mut col = v_flex()
            .id("stuck")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_1();
        let empty = Vec::new();
        let groups = self.status["stuck_groups"].as_array().unwrap_or(&empty);
        if groups.is_empty() {
            col = col.child(
                div()
                    .text_color(p.muted)
                    .child("No stuck or zombie process groups."),
            );
        }
        for g in groups {
            col = col.child(
                h_flex()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .child(
                        div()
                            .w(px(190.))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(g["root_label"].as_str().unwrap_or("?").to_string()),
                    )
                    .child(div().child(format!("stuck {} · zombie {}", g["stuck"], g["zombie"])))
                    .child(div().text_color(p.muted).child(mb(&g["rss_bytes"]))),
            );
        }
        col
    }

    fn list_remotes(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .child(div().text_sm().text_color(p.muted).child(
            "Peers are read-only. Selecting one shows its snapshot; actions stay disabled there.",
        ));
        col = col.child(
            Button::new("remote-local")
                .small()
                .ghost()
                .label("This host")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_remote = None;
                    this.refresh(cx);
                    cx.notify();
                })),
        );
        if self.remotes.is_empty() {
            col = col.child(div().text_color(p.muted).child(
                "No peers configured. Add one with: supadog remote add <name> <url> --token-stdin",
            ));
        }
        for name in self.remotes.clone() {
            let label = name.clone();
            col = col.child(
                Button::new(SharedString::from(format!("peer-{name}")))
                    .small()
                    .label(&name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_remote = Some(label.clone());
                        this.refresh(cx);
                        cx.notify();
                    })),
            );
        }
        col
    }

    fn list_doctor(&self, p: Palette) -> impl IntoElement {
        let mut col = v_flex().flex_1().min_h_0().p_3().gap_1()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Services"))
            .child(div().text_sm().child("io.supaplane.supadog — watchdog (check every 30s)"))
            .child(div().text_sm().child("io.supaplane.supadog.server — read-only API (only with --with-server)"))
            .child(div().text_sm().text_color(p.muted).child("Run `supadog doctor` in a terminal for live load state and harness paths, and `supadog install` to install."));
        if let Some(harnesses) = self.status["harnesses"].as_object() {
            col = col.child(
                div()
                    .pt_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Harness stores"),
            );
            for (name, state) in harnesses {
                col = col.child(
                    div()
                        .text_sm()
                        .child(format!("{name}: {}", state.as_str().unwrap_or("?"))),
                );
            }
        }
        col
    }

    fn actions_panel(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(p.line)
            .bg(p.panel);
        if !self.dry_run_plan.is_empty() {
            col = col.child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                "Dry-run preview: {} planned action(s). Nothing has been signalled.",
                self.dry_run_plan.len()
            )));
            for action in self.dry_run_plan.clone() {
                col = col.child(div().text_sm().child(format!(
                    "{} — {}",
                    action["action"].as_str().unwrap_or("action"),
                    action["reason"].as_str().unwrap_or("")
                )));
            }
            if model::actions_enabled(self.is_remote()) {
                if self.confirming_live {
                    col = col.child(h_flex().gap_2()
                        .child(div().text_sm().text_color(p.emergency).child("Live run revalidates PID + start time + command before signalling. Continue?"))
                        .child(Button::new("confirm-live").small().danger().label("Run live actions")
                            .on_click(cx.listener(|this, _, _, cx| this.run_live_actions(cx))))
                        .child(Button::new("cancel-live").small().ghost().label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| { this.confirming_live = false; cx.notify(); }))));
                } else {
                    col = col.child(
                        Button::new("ask-live")
                            .small()
                            .danger()
                            .label("Run these actions live…")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirming_live = true;
                                cx.notify();
                            })),
                    );
                }
            }
        }
        if let Some(note) = &self.last_action_note {
            col = col.child(div().text_sm().text_color(p.ok).child(note.clone()));
        }
        if self.is_remote() {
            col = col.child(
                div()
                    .text_sm()
                    .text_color(p.muted)
                    .child("Remote peer: observe-only. Cleanup actions are local-only."),
            );
        }
        col.child(div().text_xs().text_color(p.muted).child(format!(
            "Auto-refresh every 30s: {}",
            if self.auto_refresh { "on" } else { "off" }
        )))
    }
}

fn fetch_snapshot(remote: Option<&str>) -> Result<(Value, Value), String> {
    let (cfg, paths) = supadog_core::load_config();
    match remote {
        Some(name) => {
            let (ok, status, err) = supadog_core::remote::fetch_remote(&paths, name, "/v1/status");
            if !ok {
                return Err(format!("remote {name}: {}", err.unwrap_or_default()));
            }
            let (ok2, sessions, err2) =
                supadog_core::remote::fetch_remote(&paths, name, "/v1/sessions");
            if !ok2 {
                return Err(format!("remote {name}: {}", err2.unwrap_or_default()));
            }
            Ok((status, sessions))
        }
        None => {
            let mut noop = |_: &str| {};
            let (status, harness) =
                supadog_core::watchdog::collect_status(&cfg, false, true, &mut noop);
            let sessions = json!({
                "sessions": harness["sessions"].clone(), "workloads": harness["workloads"].clone(),
                "harnesses": harness["harnesses"].clone(), "warnings": harness["warnings"].clone(),
            });
            Ok((status, sessions))
        }
    }
}

impl Render for Main {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let body = match self.view {
            PrimaryView::Health => self.list_health(p).into_any_element(),
            PrimaryView::Workloads => self.list_workloads(p).into_any_element(),
            PrimaryView::Sessions => self.list_sessions(p, cx).into_any_element(),
            PrimaryView::Stuck => self.list_stuck(p).into_any_element(),
            PrimaryView::Remotes => self.list_remotes(p, cx).into_any_element(),
            PrimaryView::Doctor => self.list_doctor(p).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(p.bg)
            .text_color(p.fg)
            .text_size(px(14.))
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(
                cx.listener(|this, _: &ShowHealth, _, cx| this.show(PrimaryView::Health, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowWorkloads, _, cx| this.show(PrimaryView::Workloads, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowSessions, _, cx| this.show(PrimaryView::Sessions, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowStuck, _, cx| this.show(PrimaryView::Stuck, cx)))
            .on_action(
                cx.listener(|this, _: &ShowRemotes, _, cx| this.show(PrimaryView::Remotes, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ShowDoctor, _, cx| this.show(PrimaryView::Doctor, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseDetail, _, cx| {
                this.selected_remote = None;
                this.confirming_live = false;
                cx.notify();
            }))
            .child(
                TitleBar::new().child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("supadog"),
                ),
            )
            .child(self.header(p))
            .child(self.nav(p, cx))
            .child(v_flex().flex_1().min_h_0().child(body))
            .child(self.actions_panel(p, cx))
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    h_flex()
                        .px_4()
                        .py_2()
                        .bg(p.panel)
                        .border_t_1()
                        .border_color(p.line)
                        .child(div().text_sm().text_color(p.emergency).child(error)),
                )
            })
    }
}
