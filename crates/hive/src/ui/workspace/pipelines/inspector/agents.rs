use super::*;
impl TemplateEditor {
    pub(super) fn agent_settings(&self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let form = &self.inspector;
        let agent = form.agent;
        let trigger = Button::new("stage-agent")
            .small()
            .outline()
            .w_full()
            .cursor_pointer()
            .dropdown_caret(true)
            .icon(
                crate::ui::agent_logo::icon(agent, cx).text_color(cx.theme().secondary_foreground),
            )
            .label(agent.name());
        let provider = options_menu(
            trigger,
            AGENTS
                .into_iter()
                .map(|kind| (kind.name().to_owned(), agent == kind, kind))
                .collect(),
            cx,
            |s: &mut Self, agent, w, cx| {
                if s.inspector.agent == agent {
                    return;
                }
                s.inspector.agent = agent;
                s.inspector.effort.clear();
                // A mode the new CLI lacks falls back to the role's own.
                if s.inspector
                    .mode
                    .is_some_and(|mode| !pipeline_modes(agent).contains(&mode))
                {
                    s.inspector.mode = None;
                }
                s.inspector.custom_model = false;
                s.inspector.model.update(cx, |m, cx| m.set_value("", w, cx));
                ensure_models(&s.host, agent, cx);
                s.inspector.picker = ModelPicker::new(&s.host, agent, "", &s.template, w, cx);
            },
        );
        let loaded = AppState::get(cx)
            .pipelines
            .read(cx)
            .models
            .options
            .get(&(self.host.clone(), agent));
        let load_error = loaded.and_then(|r| r.as_ref().err()).cloned();
        let mut config = v_flex()
            .gap_4()
            .child(setting(Lucide::Bot, "Agent", provider, cx))
            .child(setting(Lucide::Cpu, "Model", form.picker.render(), cx));
        if form.custom_model {
            config = config.child(TextField::input(Input::new(&form.model), &form.model, cx));
        }
        if let Some(error) = load_error {
            let retry_hover = Hover::new("reload-provider-models", w, cx);
            config = config.child(
                h_flex()
                    .gap_1()
                    .child(subtle("Model list unavailable", cx).flex_1())
                    .child(
                        Button::new("reload-provider-models")
                            .cursor_pointer()
                            .small()
                            .label("Retry")
                            .tooltip(error)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                AppState::get(cx)
                                    .pipelines
                                    .clone()
                                    .update(cx, |p, cx| p.load_models(s.host.clone(), agent, cx))
                            }))
                            .smooth_hover(ButtonLook::Outline, &retry_hover, cx),
                    ),
            );
        }
        let efforts = pipeline_efforts(agent)
            .iter()
            .map(|e| {
                (
                    e.to_string(),
                    if e.is_empty() {
                        "CLI default".into()
                    } else {
                        e.to_string()
                    },
                )
            })
            .collect();
        let reasoning = setting(
            Lucide::Brain,
            "Reasoning",
            icon_choice(
                "stage-effort",
                &form.effort,
                efforts,
                |effort: &String| effort_icon(effort),
                cx,
                |s: &mut Self, e, _, _| s.inspector.effort = e,
            ),
            cx,
        );
        config
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(reasoning.flex_1().min_w_0())
                    .child(self.mode_setting(cx).flex_1().min_w_0()),
            )
            .child(self.mode_note(cx))
    }
}

/// Signal bars climb with the effort; the two levels past `xhigh` get their own marks.
/// `None` for a level a CLI adds later, which still lists without an icon.
fn effort_icon(effort: &str) -> Option<Lucide> {
    Some(match effort {
        "" => Lucide::SquareTerminal,
        "minimal" => Lucide::SignalZero,
        "low" => Lucide::SignalLow,
        "medium" => Lucide::SignalMedium,
        "high" => Lucide::SignalHigh,
        "xhigh" => Lucide::Signal,
        "max" => Lucide::Flame,
        "ultra" => Lucide::Rocket,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::effort_icon;
    use hive_core::agent::AgentKind;
    use hive_core::agent::launch::pipeline_efforts;

    #[test]
    fn every_offered_effort_has_its_own_icon() {
        for agent in [AgentKind::ClaudeCode, AgentKind::Codex] {
            let efforts = pipeline_efforts(agent);
            let mut icons: Vec<_> = efforts
                .iter()
                .map(|e| format!("{:?}", effort_icon(e).expect("offered effort has an icon")))
                .collect();
            icons.sort();
            icons.dedup();
            assert_eq!(icons.len(), efforts.len(), "{agent:?}");
        }
        assert!(effort_icon("unheard-of").is_none());
    }
}
