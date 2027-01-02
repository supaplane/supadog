//! Docker containers, databases, model servers, dev servers, and other machines.

use gpui_kit::component::{Disableable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::{
    Fold, brand_icon, button, chip, danger, empty, figure, page, panel, row, section, small,
    two_lines,
};

use super::Main;
use crate::model::{self, Pending};

fn used_by(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| format!("used by {}", names.join(" and ")))
}

fn on_ports(ports: &[u16]) -> String {
    let list = ports.iter().map(u16::to_string).collect::<Vec<_>>();
    match list.as_slice() {
        [] => String::new(),
        [one] => format!(" on port {one}"),
        many => format!(" on ports {}", many.join(", ")),
    }
}

/// A container's or service's mark, guessed from its image or program name.
fn service_mark(f: Fold, name: &str, fallback: &str) -> AnyElement {
    const KNOWN: [(&str, &str); 11] = [
        ("docker", "docker"),
        ("orbstack", "docker"),
        ("postgres", "postgres"),
        ("pgvector", "postgres"),
        ("redis", "redis"),
        ("mysql", "mysql"),
        ("mariadb", "mysql"),
        ("mongo", "mongodb"),
        ("ollama", "ollama"),
        ("lm studio", "lmstudio"),
        ("sqlite", "sqlite"),
    ];
    let name = name.to_lowercase();
    let id = KNOWN
        .iter()
        .find(|(word, _)| name.contains(word))
        .map_or(fallback, |(_, id)| id);
    brand_icon(f, id, 20.)
}

impl Main {
    pub(super) fn services_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let col = page("services");
        if self.is_remote() {
            return col.child(empty(
                f,
                "Only shown for this Mac",
                "supadog on the other machine does not share its containers and services.",
            ));
        }
        let Some(rt) = &self.runtime else {
            return col.child(empty(f, "Looking for containers and services", ""));
        };
        let containers = if rt.containers.is_empty() {
            if rt.docker_available {
                empty(
                    f,
                    "No containers",
                    "Docker is running and has nothing to do.",
                )
            } else {
                let open = rt
                    .services
                    .iter()
                    .find(|s| s.category == "Container engine");
                match open {
                    Some(engine) => empty(
                        f,
                        format!("{} isn't answering", engine.name),
                        "It may still be starting. If this stays, restart it.",
                    ),
                    None => empty(
                        f,
                        "Docker isn't running",
                        "Start Docker Desktop, OrbStack, or Colima to see containers here.",
                    ),
                }
            }
        } else {
            panel(f).children(
                rt.containers
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let running = c.state == "running";
                        let ports = supadog_core::inspector::published_ports(&c.ports);
                        let detail = [
                            Some(format!("{}{}", c.image, on_ports(&ports))),
                            used_by(&c.used_by),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(", ");
                        let busy = self.working.contains(&c.id);
                        let act = |action: &'static str| {
                            let (id, name) = (c.id.clone(), c.name.clone());
                            let label = model::docker_verb(action);
                            if action == "rm" {
                                danger((action, i), label)
                            } else {
                                button((action, i), label)
                            }
                            .disabled(!self.working.is_empty())
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.confirm(
                                        Pending::Docker {
                                            action,
                                            id: id.clone(),
                                            name: name.clone(),
                                        },
                                        cx,
                                    )
                                },
                            ))
                        };
                        row(f, i)
                            .child(service_mark(f, &c.image, "docker"))
                            .child(two_lines(f, c.name.clone(), detail))
                            .child(chip(
                                f,
                                model::capital(&c.state),
                                Some(if running { f.landed } else { f.muted }),
                            ))
                            .when(running, |el| {
                                el.child(
                                    small(f, format!("CPU {}", c.cpu_pct))
                                        .flex_none()
                                        .w(px(72.))
                                        .text_right(),
                                )
                                .child(figure(
                                    76.,
                                    c.mem_usage
                                        .split('/')
                                        .next()
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                ))
                                .child(act("stop").loading(busy))
                            })
                            .when(!running, |el| {
                                el.child(act("start").loading(busy)).child(act("rm"))
                            })
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let services = if rt.services.is_empty() {
            empty(
                f,
                "Nothing running",
                "Databases, model servers and dev servers show up here with the chats that use them.",
            )
        } else {
            panel(f).children(rt.services.iter().enumerate().map(|(i, s)| {
                let running = model::uptime_label(&s.etime)
                    .map_or("Running".into(), |time| format!("Running for {time}"));
                let detail = [
                    Some(format!("{running}{}", on_ports(&s.ports))),
                    s.owner.as_ref().map(|o| format!("started by {o}")),
                    used_by(&s.used_by),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
                row(f, i)
                    .child(service_mark(f, &s.name, &s.name))
                    .child(two_lines(f, s.name.clone(), detail))
                    .child(chip(f, s.category.clone(), None))
                    .child(
                        small(f, format!("CPU {:.0}%", s.cpu))
                            .flex_none()
                            .w(px(64.))
                            .text_right(),
                    )
                    .child(figure(72., model::size_label(s.rss_mb)))
            }))
        };
        col.child(section(f, "Docker", rt.docker_status.clone()).child(containers))
            .child(
                section(
                    f,
                    "Databases, model servers and dev servers",
                    "Idle dev servers can be stopped on Clean up.",
                )
                .child(services),
            )
    }

    pub(super) fn machines_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let col = page("machines").gap(px(16.)).child(small(
            f,
            "Other machines running supadog. You can look at them from here, but never clean them.",
        ));
        if self.remotes.is_empty() {
            return col.child(empty(
                f,
                "No machines yet",
                "Add one in Terminal: supadog remote add <name> <url> --token-stdin",
            ));
        }
        col.child(
            panel(f).children(
                self.remotes
                    .iter()
                    .enumerate()
                    .map(|(i, peer)| {
                        let viewing = self.selected_remote.as_ref() == Some(&peer.name);
                        let name = peer.name.clone();
                        let (state, color, detail) = match peer.ok {
                            Some(true) => {
                                let level = peer.level.as_deref().unwrap_or("OK");
                                let free = peer
                                    .free_pct
                                    .map_or(String::new(), |v| format!("{v:.0}% memory free, "));
                                (
                                    model::level_word(level).to_string(),
                                    f.level(level),
                                    format!(
                                        "{free}{} stuck, {} zombies",
                                        peer.stuck.unwrap_or(0),
                                        peer.zombie.unwrap_or(0)
                                    ),
                                )
                            }
                            Some(false) => (
                                "Offline".into(),
                                f.crashed,
                                peer.error.clone().unwrap_or_else(|| "No answer".into()),
                            ),
                            None => ("Checking".into(), f.muted, peer.url.clone()),
                        };
                        row(f, i)
                            .child(two_lines(f, peer.name.clone(), detail))
                            .child(chip(f, state, Some(color)))
                            .child(
                                button(("peer", i), if viewing { "Viewing" } else { "View" })
                                    .disabled(viewing)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_remote(Some(name.clone()), cx)
                                    })),
                            )
                    })
                    .collect::<Vec<_>>(),
            ),
        )
        .child(
            h_flex().child(
                button("probe", "Check all")
                    .loading(self.probing_remotes)
                    .on_click(cx.listener(|this, _, _, cx| this.probe_remotes(cx))),
            ),
        )
    }
}
