//! When supadog speaks up: what this Mac does now, what it did before, and two lines to drag.
//! Shown during setup and in Settings.

use gpui_kit::accesskit::Role;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::{Fold, LimitGraph, Line, Moved, button, chip, figure, panel, small, two_lines};

use super::Main;
use crate::model::{self, Advice, Gauge, Settings};
use crate::platform;

/// Past moments listed under the graph.
const LISTED: usize = 3;

impl Main {
    pub(super) fn ram_gb(&self) -> Option<f64> {
        self.status["metrics"]["memory"]["total_gb"]
            .as_f64()
            .filter(|_| !self.is_remote())
    }

    /// Work out what suits this Mac. Goes through all of its history, so only when that changes.
    pub(super) fn take_advice(&mut self) {
        let ram = self.ram_gb();
        self.advice = Gauge::ALL.map(|gauge| gauge.advise(&self.samples, ram));
    }

    /// Start setup from what suits this Mac, unless the user has already chosen limits.
    pub(super) fn suggest_limits(&mut self, cx: &mut Context<Self>) {
        let factory = Settings::from_config(&supadog_core::config::default_config());
        let all = |s: &Settings| Gauge::ALL.map(|gauge| s.limits_of(gauge));
        let untouched = self.suggested.unwrap_or_else(|| all(&factory));
        if all(&self.settings) != untouched {
            return;
        }
        let advice = self.advice;
        self.suggested = Some(advice.map(|a| (a.warn, a.critical)));
        if self.suggested != Some(untouched) {
            self.change_settings(|s| use_advice(s, &advice), cx);
        }
    }

    fn move_limit(&mut self, gauge: Gauge, moved: Moved, cx: &mut Context<Self>) {
        let (warn, critical) = gauge.limits();
        let limit = match moved.line {
            Line::Warn => warn,
            Line::Critical => critical,
        };
        self.settings.set(limit, moved.value as f64);
        if moved.done {
            // Saves, and looks at the machine again with the new limit.
            self.change_settings(|_| {}, cx);
        }
        cx.notify();
    }

    /// What a gauge reads at this moment.
    fn now_at(&self, gauge: Gauge) -> Option<f64> {
        let metrics = &self.status["metrics"];
        let pulse = self.beats.back().map(|b| &b.pulse);
        let live = pulse.and_then(|p| match gauge {
            Gauge::Memory => p.free_pct,
            Gauge::Swap => p.swap_gb,
            Gauge::Load => (!p.cores.is_empty()).then_some(p.load / p.cores.len() as f32),
        });
        live.map(f64::from).or_else(|| match gauge {
            Gauge::Memory => metrics["memory"]["free_pct"].as_f64(),
            Gauge::Swap => metrics["memory"]["swap_used_gb"].as_f64(),
            Gauge::Load => metrics["load"]["per_core"].as_f64(),
        })
    }

    pub(super) fn limit_picker(&self, f: Fold, cx: &mut Context<Self>) -> Div {
        v_flex().gap(px(12.)).child(self.gauge_tiles(f, cx)).child(
            panel(f)
                .child(self.limit_graph(f, cx))
                .child(self.recommendation(f, cx)),
        )
    }

    /// The three readings as they are now. Picking one shows it in the graph.
    fn gauge_tiles(&self, f: Fold, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap(px(8.))
            .children(Gauge::ALL.into_iter().map(|gauge| {
                let chosen = gauge == self.gauge;
                let (warn, critical) = self.settings.limits_of(gauge);
                let now = self.now_at(gauge);
                let color = match now {
                    Some(v) if gauge.past(v, critical) => f.crashed,
                    Some(v) if gauge.past(v, warn) => f.live,
                    _ => f.muted,
                };
                let word = if gauge.low_is_bad() { "below" } else { "at" };
                v_flex()
                    .id(gauge.label())
                    .role(Role::Button)
                    .aria_label(gauge.label())
                    .flex_1()
                    .min_w_0()
                    .px(px(12.))
                    .py(px(10.))
                    .gap(px(2.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if chosen { f.accent } else { f.subtle_border })
                    .bg(if chosen { f.selected } else { f.panel })
                    .cursor_pointer()
                    .when(!chosen, |el| el.hover(|st| st.bg(f.hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.gauge = gauge;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().flex_none().size(px(6.)).rounded_full().bg(color))
                            .child(small(f, gauge.label())),
                    )
                    .child(
                        figure(0., now.map_or("—".into(), |v| gauge.write(v)))
                            .w_auto()
                            .text_left()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        small(f, format!("Warns {word} {}", gauge.write_limit(warn)))
                            .text_size(px(11.))
                            .truncate(),
                    )
            }))
    }

    fn limit_graph(&self, f: Fold, cx: &mut Context<Self>) -> Div {
        let gauge = self.gauge;
        let (warn, critical) = self.settings.limits_of(gauge);
        let now = platform::now();
        let record = gauge.record(&self.samples, now);
        let started = self.samples.first().map(|s| s.at);
        let days = started.is_some_and(|at| now - at > 20 * 3600);
        let times = record
            .times
            .iter()
            .map(|at| {
                if days {
                    format!("{} {}", platform::weekday(*at), platform::clock(*at)).into()
                } else {
                    platform::clock(*at).into()
                }
            })
            .collect();
        let view = cx.entity();
        let graph = LimitGraph::new(
            "limits",
            f,
            record.values,
            (warn as f32, critical as f32),
            move |moved, _, cx| view.update(cx, |this, cx| this.move_limit(gauge, moved, cx)),
        )
        .max(gauge.scale(critical.max(self.advice[gauge as usize].critical)))
        .low_is_bad(gauge.low_is_bad())
        .times(times)
        .format(
            match gauge {
                Gauge::Memory => |v| Gauge::Memory.write(v as f64),
                Gauge::Swap => |v| Gauge::Swap.write(v as f64),
                Gauge::Load => |v| Gauge::Load.write(v as f64),
            },
            match gauge {
                Gauge::Memory => |v| Gauge::Memory.write_limit(v as f64),
                Gauge::Swap => |v| Gauge::Swap.write_limit(v as f64),
                Gauge::Load => |v| Gauge::Load.write_limit(v as f64),
            },
        )
        .height(188.);

        let usual = gauge
            .usual(&self.samples)
            .map(|v| format!("Usually {}", gauge.write(v)));
        let moments = gauge.moments(&self.samples, warn);
        let acted = gauge.moments(&self.samples, critical).len();
        let since = started.map_or("today".into(), |at| platform::day(at, now));
        let times = |n: usize| match n {
            1 => "once".to_string(),
            2 => "twice".to_string(),
            n => format!("{n} times"),
        };
        let said = match (moments.len(), acted) {
            _ if self.samples.len() < 2 => {
                "supadog has just started watching, so there is nothing to compare with yet."
                    .to_string()
            }
            (0, _) => "It would have stayed quiet.".into(),
            (n, 0) => format!("It would have spoken up {}.", times(n)),
            (n, acted) => format!(
                "It would have spoken up {}, and cleaned up by itself {}.",
                times(n),
                times(acted)
            ),
        };
        let newest = self.samples.last().map_or(0, |s| s.at);
        let listed = moments.iter().rev().take(LISTED).map(|m| {
            let length = model::minutes_label(m.to - m.from);
            let start = format!("{} {}", platform::day(m.from, now), platform::clock(m.from));
            let text = if m.to == newest {
                format!("Right now, since {start}")
            } else {
                format!("{start}, {length}")
            };
            chip(f, model::capital(&text), None)
        });
        v_flex()
            .p(px(16.))
            .gap(px(12.))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} since {since}", gauge.label())),
                    )
                    .children(usual.map(|text| small(f, text))),
            )
            .child(graph)
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(said))
                    // Kept as tall when empty, so nothing below jumps while a line is dragged.
                    .child(h_flex().h(px(24.)).gap(px(6.)).children(listed)),
            )
    }

    fn recommendation(&self, f: Fold, cx: &mut Context<Self>) -> Div {
        let gauge = self.gauge;
        let advice = self.advice[gauge as usize];
        let (warn, critical) = (advice.warn, advice.critical);
        let in_use = self.settings.limits_of(gauge) == (warn, critical);
        h_flex()
            .px(px(16.))
            .py(px(12.))
            .gap(px(12.))
            .items_center()
            .border_t_1()
            .border_color(f.subtle_border)
            .child(two_lines(
                f,
                format!(
                    "Recommended: warn at {}, critical at {}",
                    gauge.write_limit(warn),
                    gauge.write_limit(critical)
                ),
                advice.why(gauge, self.ram_gb()),
            ))
            .child(if in_use {
                small(f, "In use").flex_none().into_any_element()
            } else {
                button("use-advice", "Use these")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_settings(|s| s.set_both(gauge, warn, critical), cx)
                    }))
                    .into_any_element()
            })
    }
}

fn use_advice(settings: &mut Settings, advice: &[Advice; 3]) {
    for (gauge, a) in Gauge::ALL.into_iter().zip(advice) {
        settings.set_both(gauge, a.warn, a.critical);
    }
}
