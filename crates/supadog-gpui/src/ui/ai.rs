//! AI and MCP: which model gives advice, what it is told, and which tools can ask supadog.

use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use supadog_core::ai::{self, Access, Entry, Provider};
use supadog_ui::{
    Fold, brand_icon, button, chip, field, ghost, page, panel, primary, row, section, small,
    two_lines, unavailable,
};

use super::Main;
use crate::data;
use crate::model::Page;

/// Providers by what they need from the user.
const GROUPS: [(&str, &[&str]); 3] = [
    (
        "Plans you already pay for",
        &["claude-plan", "chatgpt-plan", "muse-plan"],
    ),
    (
        "API keys",
        &[
            "anthropic",
            "openai",
            "meta",
            "gemini",
            "xai",
            "minimax",
            "openrouter",
            "custom",
        ],
    ),
    ("Models on this Mac", &["ollama", "lmstudio"]),
];

impl Main {
    // ---- Doing --------------------------------------------------------------

    fn pick_provider(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_open = (self.ai_open != Some(id)).then_some(id);
        self.ai_models.clear();
        let entry = self.ai.entry(id);
        for (input, value) in [
            (&self.ai_url, entry.base_url),
            (&self.ai_model, entry.model),
            (&self.ai_key, entry.api_key),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn typed_entry(&self, cx: &App) -> Entry {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        Entry {
            base_url: read(&self.ai_url),
            model: read(&self.ai_model),
            api_key: read(&self.ai_key),
        }
    }

    fn use_provider(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let entry = self.typed_entry(cx);
        self.ai.set(id, entry);
        self.ai_answer = None;
        let config = self.ai.clone();
        let label = ai::provider(id).label;
        cx.spawn(async move |view, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { data::save_ai(&config) })
                .await;
            let _ = view.update(cx, |this, cx| match saved {
                Ok(()) => {
                    this.ai_open = None;
                    this.say(format!("{label} gives advice from now on"), false, cx);
                }
                Err(error) => this.say(error, true, cx),
            });
        })
        .detach();
        cx.notify();
    }

    fn load_models(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let entry = self.typed_entry(cx);
        self.ai_busy = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { ai::list_models(id, &entry) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.ai_busy = false;
                match found {
                    Ok(models) if models.is_empty() => this.say("No models found", true, cx),
                    Ok(models) => this.ai_models = models,
                    Err(error) => this.say(error, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prompt(&self) -> ai::Prompt {
        ai::build_prompt(
            &self.status,
            self.candidates.as_deref().unwrap_or_default(),
            self.runtime.as_ref(),
        )
    }

    fn ask_for_advice(&mut self, cx: &mut Context<Self>) {
        let (id, prompt) = (self.ai.provider.clone(), self.prompt());
        let entry = self.ai.entry(&id);
        self.ai_busy = true;
        self.ai_answer = None;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { data::ask(&id, &entry, &prompt) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.ai_busy = false;
                match answer {
                    Ok(answer) => this.ai_answer = Some(answer),
                    Err(error) => this.say(error, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Add supadog to these tools, or remove it.
    fn change_mcp(&mut self, ids: Vec<String>, add: bool, cx: &mut Context<Self>) {
        self.mcp_busy = ids.clone();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { data::change_mcp(&ids, add) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.mcp_busy.clear();
                match outcome {
                    Ok(message) => this.say(message, false, cx),
                    Err(error) => this.say(error, true, cx),
                }
                this.load_tools(cx);
            });
        })
        .detach();
    }

    // ---- Showing ------------------------------------------------------------

    pub(super) fn ai_page(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        page("ai")
            // Nothing to ask until there is someone to ask.
            .when(self.ai.is_set_up(), |el| el.child(self.advice(f, cx)))
            .child(
                section(
                    f,
                    "Who gives advice",
                    "Use a plan you already have, bring a key, or keep it on this Mac.",
                )
                .child(self.provider_list(&[], f, cx)),
            )
            .child(
                section(
                    f,
                    "Let your AI tools ask supadog",
                    "Adds a read-only MCP server, so an agent can see memory, chats and services before it starts something heavy.",
                )
                .child(self.mcp_list(f, cx)),
            )
    }

    /// The providers in their groups. `skip` hides groups by title, for the shorter setup list.
    pub(super) fn provider_list(
        &self,
        skip: &[&str],
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let groups: Vec<AnyElement> = GROUPS
            .iter()
            .filter(|(title, _)| !skip.contains(title))
            .map(|(title, ids)| {
                let rows: Vec<AnyElement> = ids
                    .iter()
                    .enumerate()
                    .map(|(i, id)| self.provider_row(i, ai::provider(id), f, cx))
                    .collect();
                v_flex()
                    .gap(px(8.))
                    .child(small(f, *title).font_weight(FontWeight::MEDIUM))
                    .child(panel(f).children(rows))
                    .into_any_element()
            })
            .collect();
        v_flex().gap(px(16.)).children(groups)
    }

    fn provider_row(
        &self,
        index: usize,
        p: &'static Provider,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.ai_open == Some(p.id);
        let in_use = self.ai.provider == p.id && self.ai.is_set_up();
        let installed = self.ai_plans.contains(&p.id);
        let has_key = !self.ai.entry(p.id).api_key.is_empty();
        let state = match p.access {
            _ if in_use => Some(("In use", Some(f.landed))),
            Access::Plan { .. } if installed => Some(("Installed", None)),
            Access::Plan { .. } => Some(("Not installed", Some(f.muted))),
            _ if has_key => Some(("Key saved", None)),
            _ => None,
        };
        let head = row(f, index)
            .id(p.id)
            .cursor_pointer()
            .hover(|s| s.bg(f.hover))
            .when(open, |el| el.bg(f.selected))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_provider(p.id, window, cx)))
            .child(brand_icon(f, p.id, 22.))
            .child(two_lines(f, p.label, p.hint))
            .children(state.map(|(label, color)| chip(f, label, color)));
        if !open {
            return head.into_any_element();
        }
        v_flex()
            .child(head)
            .child(self.provider_form(p, installed, in_use, f, cx))
            .into_any_element()
    }

    fn provider_form(
        &self,
        p: &'static Provider,
        installed: bool,
        in_use: bool,
        f: Fold,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let line = |label: &'static str, state: &Entity<InputState>, secret: bool| {
            let input = field(f, state).when(secret, |el| el.mask_toggle());
            h_flex()
                .gap(px(12.))
                .items_center()
                .child(small(f, label).flex_none().w(px(64.)))
                .child(div().flex_1().min_w_0().child(input))
        };
        let plan = matches!(p.access, Access::Plan { .. });
        let own_address = matches!(p.access, Access::Local) || p.id == "custom";
        let typed = self.ai_model.read(cx).value().to_lowercase();
        let picked = self.ai_models.iter().any(|m| m.to_lowercase() == typed);
        let models: Vec<_> = self
            .ai_models
            .iter()
            .filter(|m| picked || typed.is_empty() || m.to_lowercase().contains(&typed))
            .take(8)
            .cloned()
            .collect();
        v_flex()
            .px(px(16.))
            .pb(px(16.))
            .pl(px(50.))
            .gap(px(12.))
            .bg(f.selected)
            .when(!plan, |el| {
                el.when(own_address, |el| {
                    el.child(line("Address", &self.ai_url, false))
                })
                .when(!matches!(p.access, Access::Local), |el| {
                    el.child(line("Key", &self.ai_key, true))
                })
                .child(line("Model", &self.ai_model, false))
                .when(!models.is_empty(), |el| {
                    el.child(h_flex().pl(px(76.)).gap(px(4.)).flex_wrap().children(
                        models.into_iter().map(|name| {
                            let choice = name.clone();
                            button(SharedString::from(format!("model-{name}")), name).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    let choice = choice.clone();
                                    this.ai_model.update(cx, |input, cx| {
                                        input.set_value(choice, window, cx)
                                    });
                                    cx.notify();
                                }),
                            )
                        }),
                    ))
                })
            })
            .when(plan && !installed, |el| {
                el.child(small(
                    f,
                    "Install its command-line tool and sign in there first.",
                ))
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .child({
                        let use_it =
                            primary("use-provider", if in_use { "Save" } else { "Use this" });
                        if plan && !installed {
                            unavailable(f, use_it)
                        } else {
                            use_it.on_click(
                                cx.listener(move |this, _, _, cx| this.use_provider(p.id, cx)),
                            )
                        }
                    })
                    .when(!plan, |el| {
                        el.child(
                            button("load-models", "List models")
                                .loading(self.ai_busy)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.load_models(p.id, cx)),
                                ),
                        )
                    }),
            )
    }

    /// Ask what to close, read the answer, and see exactly what was sent.
    pub(super) fn advice(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let title = "Advice";
        if !self.ai.is_set_up() {
            return section(
                f,
                title,
                "A model you already have can suggest what to close. Pick one, then ask.",
            )
            .child(h_flex().child(
                button("connect-ai", "Choose a model").on_click(
                    cx.listener(|this, _, window, cx| this.open_page(Page::Ai, window, cx)),
                ),
            ));
        }
        let p = ai::provider(&self.ai.provider);
        section(
            f,
            title,
            "Sends numbers and program names, never chat titles, folders or command lines.",
        )
        .child(
            h_flex()
                .gap(px(8.))
                .child(
                    button("ask", format!("Ask {} what to close", p.label))
                        .loading(self.ai_busy)
                        .on_click(cx.listener(|this, _, _, cx| this.ask_for_advice(cx))),
                )
                .child(
                    ghost(
                        "show-prompt",
                        if self.ai_show_prompt {
                            "Hide what is sent"
                        } else {
                            "Show what is sent"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_show_prompt = !this.ai_show_prompt;
                        cx.notify();
                    })),
                ),
        )
        .when_some(self.ai_answer.clone(), |el, answer| {
            el.child(
                panel(f).child(
                    h_flex()
                        .p(px(16.))
                        .gap(px(12.))
                        .items_start()
                        .child(brand_icon(f, p.id, 20.))
                        .child(
                            v_flex().flex_1().min_w_0().gap(px(8.)).children(
                                answer_lines(&answer)
                                    .into_iter()
                                    .map(|line| div().line_height(relative(1.5)).child(line)),
                            ),
                        ),
                ),
            )
        })
        .when(self.ai_show_prompt, |el| {
            el.child(
                div()
                    .id("prompt")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .p(px(16.))
                    .rounded(px(12.))
                    .bg(f.inset)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .text_color(f.secondary)
                    .child(self.prompt().text),
            )
        })
    }

    pub(super) fn mcp_list(&self, f: Fold, cx: &mut Context<Self>) -> impl IntoElement {
        let missing: Vec<String> = self
            .mcp_targets
            .iter()
            .filter(|t| t.detected && t.automatic && !t.installed)
            .map(|t| t.id.clone())
            .collect();
        let busy = !self.mcp_busy.is_empty();
        let rows: Vec<AnyElement> = self
            .mcp_targets
            .iter()
            .filter(|t| t.detected)
            .enumerate()
            .map(|(i, t)| {
                let (id, installed) = (t.id.clone(), t.installed);
                row(f, i)
                    .child(brand_icon(f, &t.id, 22.))
                    .child(two_lines(f, t.name.clone(), t.note.clone()))
                    .when(installed, |el| {
                        el.child(chip(f, "Connected", Some(f.landed)))
                    })
                    .when(t.automatic, |el| {
                        el.child(
                            button(
                                SharedString::from(format!("mcp-{}", t.id)),
                                if installed { "Remove" } else { "Add" },
                            )
                            .loading(self.mcp_busy.contains(&t.id))
                            .disabled(busy)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.change_mcp(vec![id.clone()], !installed, cx)
                                },
                            )),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let none = rows.is_empty();
        v_flex()
            .gap(px(12.))
            .child(panel(f).children(rows).when(none, |el| {
                el.child(small(f, "No AI tools found on this Mac.").p(px(16.)))
            }))
            .when(missing.len() > 1, |el| {
                el.child(
                    h_flex().child(
                        primary("mcp-all", format!("Add to all {}", missing.len()))
                            .loading(busy)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_mcp(missing.clone(), true, cx)
                            })),
                    ),
                )
            })
    }
}

/// An answer as separate points, without the Markdown models like to add.
fn answer_lines(answer: &str) -> Vec<String> {
    answer
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches(['-', '*', '•'])
                .trim()
                .replace("**", "")
                .replace('`', "")
        })
        .filter(|line| !line.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` brings a `test` of its own.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn answers_lose_their_markdown() {
        assert_eq!(
            answer_lines("- **Quit** `Firefox`: frees 1.2 GB\n\n* Stop the dev server"),
            ["Quit Firefox: frees 1.2 GB", "Stop the dev server"]
        );
    }

    #[test]
    fn every_provider_is_listed_once() {
        let mut listed: Vec<&str> = GROUPS.iter().flat_map(|(_, ids)| *ids).copied().collect();
        let mut known: Vec<&str> = ai::PROVIDERS.iter().map(|p| p.id).collect();
        listed.sort();
        known.sort();
        assert_eq!(listed, known);
    }
}
