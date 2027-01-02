//! Disk: what can be deleted without losing work, and what else takes the space.

use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_core::cleanup::{Outcome, Tier};
use supadog_core::disk::{Biggest, DiskReport, Group, Reclaim, Sized as Entry};
use supadog_core::util::home_dir;
use supadog_ui::{
    Fold, brand_icon, button, chip, empty, figure, icon, icon_button, meter, page, panel, primary,
    row, section, small, two_lines,
};

use super::Main;
use crate::model::{self, Pending};
use crate::{data, platform};

/// Scan again when the page opens and the last list is older than this.
const FRESH: std::time::Duration = std::time::Duration::from_secs(600);

/// What the Disk page knows.
#[derive(Default)]
pub(super) struct DiskState {
    report: Option<DiskReport>,
    at: Option<std::time::Instant>,
    pub scanning: bool,
    big: Option<Biggest>,
    looking: bool,
}

impl Main {
    /// Called when the page opens.
    pub(super) fn open_disk(&mut self, cx: &mut Context<Self>) {
        if self.disk.at.is_none_or(|at| at.elapsed() > FRESH) {
            self.scan_disk(cx);
        }
    }

    pub(super) fn scan_disk(&mut self, cx: &mut Context<Self>) {
        if self.disk.scanning {
            return;
        }
        self.disk.scanning = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let report = cx.background_executor().spawn(async { data::disk() }).await;
            let _ = view.update(cx, |this, cx| {
                this.disk.report = Some(report);
                this.disk.at = Some(std::time::Instant::now());
                this.disk.scanning = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn look_for_big(&mut self, cx: &mut Context<Self>) {
        if self.disk.looking {
            return;
        }
        self.disk.looking = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let big = cx
                .background_executor()
                .spawn(async { data::biggest() })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.disk.big = Some(big);
                this.disk.looking = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn delete(&mut self, items: Vec<Reclaim>, cx: &mut Context<Self>) {
        self.working = items.iter().map(|i| i.key.clone()).collect();
        cx.spawn(async move |view, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { data::free_disk(&items) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.working.clear();
                match outcome {
                    Ok(results) => {
                        if results.iter().any(|r| r.outcome == Outcome::Done) {
                            this.cleaned += 1;
                            this.sound(platform::Sound::Done);
                        }
                        // Say why when nothing happened, instead of only counting.
                        let text = match results.as_slice() {
                            [one] if one.outcome != Outcome::Done => {
                                format!("{}: {}", one.title, one.detail)
                            }
                            all => model::summarize_deleted(all),
                        };
                        let failed = results.iter().any(|r| r.outcome == Outcome::Failed);
                        this.say(text, failed, cx);
                    }
                    Err(error) => this.say(error, true, cx),
                }
                this.scan_disk(cx);
                this.load_doctor(cx);
            });
        })
        .detach();
    }

    pub(super) fn disk_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let col = page("disk");
        if self.is_remote() {
            return col.child(empty(
                f,
                "Only shown for this Mac",
                "supadog on the other machine does not share what is on its disk.",
            ));
        }
        let items = self.disk.report.as_ref().map_or(&[][..], |r| &r.items);
        let of = |group: Group| -> Vec<Reclaim> {
            items.iter().filter(|i| i.group == group).cloned().collect()
        };
        let busy = self.disk.report.as_ref().map_or(0, |r| r.busy_worktrees);
        let builds = match busy {
            0 => "Only folders git ignores, in worktrees untouched for two days.".to_string(),
            1 => "Only folders git ignores, in worktrees untouched for two days. 1 worktree is in use and not listed.".into(),
            n => format!("Only folders git ignores, in worktrees untouched for two days. {n} worktrees are in use and not listed."),
        };
        let groups = [
            (
                Group::Cache,
                "Caches",
                "Their tools fill them again.".to_string(),
            ),
            (Group::Build, "Build files in idle worktrees", builds),
            (
                Group::Tool,
                "Docker and simulators",
                "Docker volumes are never touched.".into(),
            ),
        ];
        col.child(self.disk_verdict(items, f, cx))
            .children(groups.into_iter().filter_map(|(group, title, note)| {
                let items = of(group);
                (!items.is_empty()).then(|| {
                    section(f, title, note).child(
                        panel(f).children(
                            items
                                .iter()
                                .enumerate()
                                .map(|(i, item)| self.reclaim_row(i, item, f, cx))
                                .collect::<Vec<_>>(),
                        ),
                    )
                })
            }))
            .child(self.big_things(f, cx))
    }

    fn disk_verdict(&self, items: &[Reclaim], f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.beats.back().map(|b| &b.pulse);
        let (free, total) = (
            now.and_then(|p| p.disk_free_gb),
            now.and_then(|p| p.disk_total_gb),
        );
        let safe: Vec<Reclaim> = items
            .iter()
            .filter(|i| i.tier == Tier::Safe && i.blocked.is_none())
            .cloned()
            .collect();
        let open: f64 = items
            .iter()
            .filter(|i| i.blocked.is_none())
            .map(|i| i.mb)
            .sum();
        let detail = match (&self.disk.report, open > 0.0) {
            (None, _) => "Adding up caches, build files, and leftovers.".to_string(),
            (Some(_), true) => format!(
                "About {} can go without losing work. Nothing is deleted until you confirm.",
                model::size_label(open)
            ),
            (Some(_), false) => "Nothing worth deleting right now.".into(),
        };
        let working = !self.working.is_empty();
        v_flex()
            .gap(px(16.))
            .pt(px(8.))
            .child(
                h_flex()
                    .gap(px(24.))
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .line_height(relative(1.15))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(free.map_or("Disk".into(), |gb| {
                                        format!("{} free", model::size_label(gb as f64 * 1024.0))
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .text_color(f.secondary)
                                    .child(detail),
                            ),
                    )
                    .when(!safe.is_empty(), |el| {
                        el.child(
                            primary("delete-safe", "Clear caches")
                                .loading(working)
                                .disabled(working)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm(Pending::Disk(safe.clone()), cx)
                                })),
                        )
                    }),
            )
            .when_some(free.zip(total), |el, (free, total)| {
                let used = 1.0 - (free / total.max(1.0)) as f64;
                el.child(
                    v_flex()
                        .gap(px(6.))
                        .child(meter(f, used, if used > 0.9 { f.live } else { f.ink }))
                        .child(small(
                            f,
                            format!(
                                "{:.0}% of {} used",
                                used * 100.0,
                                model::size_label(total as f64 * 1024.0)
                            ),
                        )),
                )
            })
    }

    fn reclaim_row(
        &self,
        i: usize,
        item: &Reclaim,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mark = if item.id.starts_with("docker-") {
            brand_icon(f, "docker", 18.)
        } else {
            let name = match (item.group, item.id.as_str()) {
                (_, "simulators") => IconName::Smartphone,
                (Group::Build, _) => IconName::GitBranch,
                (_, "xcode" | "clang" | "go") => IconName::Hammer,
                (_, "playwright") => IconName::Globe,
                _ => IconName::Package,
            };
            h_flex()
                .flex_none()
                .size(px(18.))
                .justify_center()
                .items_center()
                .child(icon(name, 16., f.muted))
                .into_any_element()
        };
        let asked = item.clone();
        row(f, i)
            .child(mark)
            .child(two_lines(f, item.title.clone(), item.detail.clone()))
            .when_some(item.blocked.clone(), |el, why| {
                el.child(chip(f, why, Some(f.muted)))
            })
            .child(figure(72., model::size_label(item.mb)))
            .child(h_flex().flex_none().w(px(72.)).justify_end().when(
                item.blocked.is_none(),
                |el| {
                    el.child(
                        button(SharedString::from(format!("rm-{}", item.key)), "Delete")
                            .loading(self.working.contains(&item.key))
                            .disabled(!self.working.is_empty())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm(Pending::Disk(vec![asked.clone()]), cx)
                            })),
                    )
                },
            ))
    }

    fn big_things(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let home = home_dir().to_string_lossy().into_owned();
        let list = |title: &'static str, entries: &[Entry]| {
            let largest = entries.first().map_or(1.0, |e| e.mb.max(1.0));
            v_flex()
                .gap(px(8.))
                .child(small(f, title))
                .child(panel(f).children(entries.iter().enumerate().map(|(i, e)| {
                    let path = e.path.clone();
                    row(f, i)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(model::tidy_path(&e.path, &home)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .w(px(120.))
                                .child(meter(f, e.mb / largest, f.ink)),
                        )
                        .child(figure(72., model::size_label(e.mb)))
                        .child(
                            icon_button(
                                SharedString::from(format!("show-{title}-{i}")),
                                IconName::FolderSearch,
                                "Show in Finder",
                            )
                            .on_click(move |_, _, _| platform::show_in_finder(&path)),
                        )
                })))
        };
        let looking = self.disk.looking;
        let el = section(
            f,
            "What else is big",
            "Looks through your home folder. macOS may ask about Documents and Downloads. supadog only shows these, it never deletes them.",
        );
        match &self.disk.big {
            Some(big) if !looking => el
                .when(!big.folders.is_empty(), |el| {
                    el.child(list("Folders", &big.folders))
                })
                .when(!big.files.is_empty(), |el| {
                    el.child(list("Files", &big.files))
                }),
            _ => el.child(
                h_flex().child(
                    button(
                        "look",
                        if looking {
                            "Looking, this can take a minute"
                        } else {
                            "Find big folders and files"
                        },
                    )
                    .loading(looking)
                    .disabled(looking)
                    .on_click(cx.listener(|this, _, _, cx| this.look_for_big(cx))),
                ),
            ),
        }
    }
}
