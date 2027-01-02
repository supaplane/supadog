//! Controls, surfaces, and how they arrive.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_ui::*;

use crate::book::{Book, Pose, group, named};
use crate::shots;

pub const BUTTON_POSES: &[(&str, Pose)] = &[
    ("hover", |window, cx| shots::hover("rest-1", window, cx)),
    ("pressed", |window, cx| shots::press("rest-0", window, cx)),
    ("focus", |window, cx| shots::tab(2, window, cx)),
    ("tooltip", |window, cx| {
        shots::hover("rest-icon", window, cx)
    }),
];

pub const FIELD_POSES: &[(&str, Pose)] = &[("focus", |window, cx| {
    shots::tab(1, window, cx);
    shots::select_all(window, cx);
})];

/// The library's keyboard focus ring, drawn by hand so that it can stay on the page.
fn ringed(f: Fold, button: Button) -> Div {
    div().relative().child(button.border_color(f.focus)).child(
        div()
            .absolute()
            .top(px(-3.))
            .left(px(-3.))
            .right(px(-3.))
            .bottom(px(-3.))
            .rounded(px(11.))
            .border(px(3.))
            .border_color(f.focus.opacity(0.5)),
    )
}

pub fn buttons(_: &mut Book, f: Fold, _: &mut Window, cx: &mut Context<Book>) -> AnyElement {
    type Make = fn(ElementId, &'static str) -> Button;
    let kinds: [(&str, Make, &'static str); 4] = [
        ("Primary", |id, label| primary(id, label), "Clean up 4.2 GB"),
        ("Secondary", |id, label| button(id, label), "Cancel"),
        ("Ghost", |id, label| ghost(id, label), "Show details"),
        ("Danger", |id, label| danger(id, label), "End session"),
    ];
    let theme = cx.theme();
    let held = [
        (theme.button_primary_hover, theme.button_primary_active),
        (theme.button_hover, theme.button_active),
        (f.hover, theme.button_active),
        (theme.button_danger_hover, theme.button_danger_active),
    ];
    let head = |name: &'static str| small(f, name).w(px(132.)).flex_none();
    let cell = |el: AnyElement| h_flex().w(px(132.)).flex_none().child(el);
    let id = |state: &str, i: usize| ElementId::Name(format!("{state}-{i}").into());
    let mut table = v_flex().gap(px(14.)).child(
        h_flex()
            .gap(px(12.))
            .child(small(f, "").w(px(72.)).flex_none())
            .children(["Rest", "Hover", "Pressed", "Focus", "Disabled"].map(head)),
    );
    for (i, (name, make, label)) in kinds.into_iter().enumerate() {
        table = table.child(
            h_flex()
                .gap(px(12.))
                .child(small(f, name).w(px(72.)).flex_none())
                .child(cell(make(id("rest", i), label).into_any_element()))
                .child(cell(
                    make(id("hover", i), label).bg(held[i].0).into_any_element(),
                ))
                .child(cell(
                    make(id("pressed", i), label)
                        .bg(held[i].1)
                        .top(px(1.))
                        .into_any_element(),
                ))
                .child(cell(
                    ringed(f, make(id("focus", i), label)).into_any_element(),
                ))
                .child(cell(
                    make(id("off", i), label).disabled(true).into_any_element(),
                )),
        );
    }
    v_flex()
        .gap(px(28.))
        .child(table)
        .child(
            group(f, "Busy").child(
                h_flex()
                    .gap(px(10.))
                    .child(primary("busy-0", "Cleaning up").loading(true))
                    .child(button("busy-1", "Refreshing").loading(true))
                    .child(danger("busy-2", "Ending session").loading(true)),
            ),
        )
        .child(
            group(f, "With an icon").child(
                h_flex()
                    .gap(px(10.))
                    .child(button("icon-0", "Refresh").icon(IconName::RefreshCw))
                    .child(primary("icon-1", "Add service").icon(IconName::Plus))
                    .child(icon_button("rest-icon", IconName::Settings, "Settings"))
                    .child(icon_button("rest-icon-2", IconName::Ellipsis, "More").disabled(true)),
            ),
        )
        .child(
            group(f, "Not available yet").child(
                h_flex()
                    .gap(px(10.))
                    .child(unavailable(f, primary("gone-0", "Clean up")))
                    .child(unavailable(f, button("gone-1", "Restart")))
                    .child(unavailable(f, danger("gone-2", "End session"))),
            ),
        )
        .into_any_element()
}

pub fn choices(book: &mut Book, f: Fold, _: &mut Window, cx: &mut Context<Book>) -> AnyElement {
    let view = cx.entity();
    let step = view.clone();
    v_flex()
        .gap(px(26.))
        .child(group(f, "Segmented").child(h_flex().child(segmented(
            "range",
            f,
            ["1 hour", "6 hours", "24 hours"],
            book.choice,
            move |i, _, cx| {
                view.update(cx, |book, cx| {
                    book.choice = i;
                    cx.notify();
                })
            },
        ))))
        .child(group(f, "Stepper").child(h_flex().child(stepper(
            "limit",
            f,
            format!("{} GB", book.count),
            move |by, _, cx| {
                step.update(cx, |book, cx| {
                    book.count = (book.count + by).max(1);
                    cx.notify();
                })
            },
        ))))
        .child(
            group(f, "Keys").child(
                h_flex()
                    .gap(px(8.))
                    .children(["⌘R", "⌘⇧K", "esc", "R", "↩"].map(|keys| keycap(f, keys))),
            ),
        )
        .child(
            group(f, "Side by side").child(
                h_flex()
                    .gap(px(10.))
                    .child(segmented("side", f, ["All", "Idle"], 0, |_, _, _| {}))
                    .child(stepper("side-step", f, "30 min", |_, _, _| {}))
                    .child(button("side-button", "Refresh"))
                    .child(keycap(f, "⌘R")),
            ),
        )
        .into_any_element()
}

pub fn fields(book: &mut Book, f: Fold, _: &mut Window, cx: &mut Context<Book>) -> AnyElement {
    let on = cx.listener(|book, on: &bool, _, cx| {
        book.on = *on;
        cx.notify();
    });
    v_flex()
        .gap(px(26.))
        .child(
            group(f, "Text field").child(
                v_flex()
                    .w(px(360.))
                    .gap(px(10.))
                    .child(field(f, &book.filled_field))
                    .child(field(f, &book.empty_field))
                    .child(field(f, &book.disabled_field).disabled(true)),
            ),
        )
        .child(
            group(f, "Switch").child(
                v_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        Switch::new("on")
                            .label("Warn me before memory runs out")
                            .checked(book.on)
                            .on_change(on),
                    )
                    .child(Switch::new("off").label("Start at login"))
                    .child(Switch::new("small").small().label("Small").checked(true))
                    .child(
                        Switch::new("gone")
                            .label("Needs full disk access")
                            .checked(true)
                            .disabled(true),
                    ),
            ),
        )
        .child(
            group(f, "Checkbox").child(
                v_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        Checkbox::new("yes")
                            .label("Idle sessions, 3.1 GB")
                            .checked(true),
                    )
                    .child(Checkbox::new("no").label("Browser helpers, 640 MB"))
                    .child(
                        Checkbox::new("never")
                            .label("Sessions with unsaved work")
                            .disabled(true),
                    ),
            ),
        )
        .into_any_element()
}

pub fn chips(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let all = || {
        h_flex()
            .flex_wrap()
            .gap(px(8.))
            .child(chip(f, "Working", Some(f.live)))
            .child(chip(f, "Healthy", Some(f.landed)))
            .child(chip(f, "Emergency", Some(f.crashed)))
            .child(chip(f, "Paused", Some(f.muted)))
            .child(chip(f, "3 idle", None))
            .child(chip(f, "main", None))
    };
    v_flex()
        .gap(px(26.))
        .child(group(f, "On the page").child(all()))
        .child(group(f, "On a panel").child(panel(f).p(px(16.)).child(all())))
        .child(
            group(f, "Health levels").child(
                h_flex().gap(px(8.)).children(
                    ["OK", "WARN", "EMERGENCY", "UNKNOWN"]
                        .map(|level| chip(f, level, Some(f.level(level)))),
                ),
            ),
        )
        .into_any_element()
}

pub fn rows(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let sessions = [
        (
            "claude",
            "Fix the flaky worktree test",
            "supaplane, working for 12 minutes",
            "Working",
            f.live,
            0.82,
            "3.4 GB",
        ),
        (
            "codex",
            "Write the release notes",
            "supaplane, idle for 3 hours",
            "Idle",
            f.muted,
            0.41,
            "1.7 GB",
        ),
        (
            "opencode",
            "A much longer title that has to give way before it pushes the numbers off the edge of the panel",
            "~/projects/supaplane/supadog/worktrees/flaky-worktree-test/crates/supadog-core/src/collector.rs",
            "Idle",
            f.muted,
            0.2,
            "812 MB",
        ),
        (
            "gemini",
            "Untitled session",
            "",
            "Crashed",
            f.crashed,
            0.02,
            "64 MB",
        ),
    ];
    v_flex()
        .gap(px(24.))
        .child(
            section(
                f,
                "Sessions",
                "Newest first. supadog only ends the ones you pick.",
            )
            .child(panel(f).children(sessions.into_iter().enumerate().map(
                |(i, (id, title, detail, state, dot, share, size))| {
                    row(f, i)
                        .child(brand_icon(f, id, 18.))
                        .child(two_lines(f, title, detail))
                        .child(chip(f, state, Some(dot)))
                        .child(div().w(px(96.)).child(meter(f, share, f.ink)))
                        .child(figure(64., size))
                        .child(icon_button(("more", i), IconName::Ellipsis, "More"))
                },
            ))),
        )
        .child(
            h_flex()
                .items_start()
                .gap(px(16.))
                .child(
                    panel(f)
                        .flex_1()
                        .p(px(16.))
                        .child(two_lines(f, "12.4 GB", "Chat tools")),
                )
                .child(panel(f).flex_1().p(px(16.)).child(two_lines(
                    f,
                    "3.1 GB",
                    "Services, in a panel of the same width",
                ))),
        )
        .child(
            section(f, "Services", "").child(
                panel(f)
                    .child(
                        row(f, 0)
                            .child(brand_icon(f, "postgres", 18.))
                            .child(two_lines(f, "postgres", "Port 5432, up 6 days"))
                            .child(figure(72., "214 MB"))
                            .child(danger("stop", "Stop")),
                    )
                    .child(facts(
                        f,
                        "Started by Docker, from the supaplane compose file.",
                        &[
                            ("Command", "postgres -c shared_buffers=128MB".into()),
                            ("Folder", "/var/lib/postgresql/data".into()),
                            ("Process", "48211".into()),
                            ("Left out", String::new()),
                        ],
                    )),
            ),
        )
        .into_any_element()
}

pub fn empty_state(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    v_flex()
        .gap(px(20.))
        .child(empty(
            f,
            "No sessions running",
            "Start one in Claude Code, Codex or any tool supadog knows, and it shows up here.",
        ))
        .child(empty(f, "Nothing to clean up", ""))
        .into_any_element()
}

fn stage(f: Fold, height: f32) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .bg(f.app)
        .border_1()
        .border_color(f.subtle_border)
        .child(v_flex().p(px(20.)).gap(px(10.)).children((0..4).map(|i| {
            panel(f).child(
                row(f, 0)
                    .child(brand_icon(f, "claude", 18.))
                    .child(two_lines(f, "A session behind", "supaplane"))
                    .child(figure(64., format!("{}.4 GB", i + 1))),
            )
        })))
}

pub fn dialogs(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    v_flex()
        .gap(px(20.))
        .child(
            stage(f, 300.).child(
                dialog(
                    f,
                    "End 3 idle sessions?",
                    small(
                        f,
                        "This frees about 5.9 GB. Each session keeps its history, so you can resume it later.",
                    ),
                    [
                        button("keep", "Keep them").into_any_element(),
                        primary("end", "End 3 sessions").into_any_element(),
                    ],
                ),
            ),
        )
        .child(
            stage(f, 300.).child(
                dialog(
                    f,
                    "Force quit postgres?",
                    small(f, "It did not stop when asked. Work it has not saved will be lost."),
                    [
                        button("wait", "Keep waiting").into_any_element(),
                        danger("force", "Force quit").into_any_element(),
                    ],
                ),
            ),
        )
        .child(
            stage(f, 300.).child(
                dialog(
                    f,
                    "End this session?",
                    small(f, "It has unsaved work in 3 files. Save or discard it first, then you can end the session here."),
                    [
                        button("back", "Keep it").into_any_element(),
                        unavailable(f, danger("blocked", "End session")).into_any_element(),
                    ],
                ),
            ),
        )
        .into_any_element()
}

pub fn notices(_: &mut Book, f: Fold, _: &mut Window, _: &mut Context<Book>) -> AnyElement {
    let close = |id: &'static str| icon_button(id, IconName::X, "Dismiss");
    v_flex()
        .gap(px(16.))
        .child(stage(f, 190.).child(notice(f, "Freed 5.9 GB", false, close("n0"))))
        .child(stage(f, 190.).child(notice(
            f,
            "Could not end the session. It belongs to another user.",
            true,
            close("n1"),
        )))
        .child(stage(f, 190.).child(notice(
            f,
            "supadog could not read the settings file, so it is using the defaults. Fix or remove ~/.config/supadog/config.toml and open supadog again.",
            true,
            close("n2"),
        )))
        .into_any_element()
}

pub fn entrance(book: &mut Book, f: Fold, _: &mut Window, cx: &mut Context<Book>) -> AnyElement {
    let played = book.played;
    v_flex()
        .gap(px(20.))
        .child(
            h_flex().gap(px(10.)).child(
                button("replay", "Play again").on_click(cx.listener(|book, _, _, cx| {
                    book.played += 1;
                    cx.notify();
                })),
            ),
        )
        .child(small(
            f,
            "160 ms on Fold's curve: a fade with a rise of 6 px for a page, 10 px for a dialog, and 8 px for a notice. Buttons dip 1 px while held.",
        ))
        .child(
            h_flex()
                .items_start()
                .gap(px(20.))
                .child(named(
                    f,
                    "Page",
                    reveal(
                        ("page", played),
                        panel(f)
                            .w(px(300.))
                            .child(row(f, 0).child(two_lines(f, "Fix the flaky test", "supaplane")))
                            .child(row(f, 1).child(two_lines(f, "Write the notes", "supaplane"))),
                    ),
                ))
                .child(named(
                    f,
                    "Dialog and notice",
                    div().id(("over", played)).child(
                        stage(f, 260.)
                            .w(px(520.))
                            .child(dialog(
                                f,
                                "End this session?",
                                small(f, "You can resume it later."),
                                [
                                    button("no", "Keep it").into_any_element(),
                                    primary("yes", "End session").into_any_element(),
                                ],
                            )),
                    ),
                )),
        )
        .into_any_element()
}
