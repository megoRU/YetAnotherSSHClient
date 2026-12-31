use super::*;

impl Client {
    pub fn onboarding(&self, step: u8, cx: &Context<Self>) -> Div {
        let p = self.ui.palette();
        let accent = p.accent;
        let mut progress = row().gap(px(8.)).mb(px(20.));
        for n in 1..=3 {
            progress = progress.child(
                div()
                    .flex_1()
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(rgba(p.border))
                    .when(n <= step, |d| d.bg(rgb(accent))),
            );
        }
        let (glyph, title) = match step {
            1 => ("languages", "onboarding.stepLanguage"),
            2 => ("palette", "onboarding.stepTheme"),
            _ => ("terminal", "onboarding.stepTerminal"),
        };
        let mut content = column().min_h(px(340.)).pb(px(24.)).child(
            row()
                .gap(px(12.))
                .mb(px(24.))
                .child(icon(glyph, 20.).text_color(rgb(accent)))
                .child(
                    div()
                        .text_size(px(self.font() * 1.17))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.t(title)),
                ),
        );
        let item = || {
            self.surface()
                .flex()
                .items_center()
                .gap(px(16.))
                .rounded(px(16.))
                .bg(rgb(p.hover))
                .p(px(20.))
        };
        let setting = |label: &str, hint: &str, field: &str| {
            item()
                .py(px(if step == 2 { 20. } else { 16. }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(if step == 2 { self.font() + 2. } else { 14. }))
                                .child(self.t(label)),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_size(px(12.))
                                .opacity(0.6)
                                .child(self.t(hint)),
                        ),
                )
                .child(self.setting_control(field, cx))
        };
        match step {
            1 => {
                let mut languages = column().gap(px(16.));
                for (id, code, label) in [
                    ("ru", "RU", "Русский"),
                    ("en", "EN", "English"),
                    ("sov", "СССР", "Советский"),
                ] {
                    languages = languages.child(
                        item()
                            .id(id)
                            .cursor_pointer()
                            .hover(move |d| d.border_color(rgb(accent)))
                            .child(
                                center()
                                    .h(px(21.))
                                    .w(px(if id == "sov" { 32. } else { 28. }))
                                    .rounded(px(3.))
                                    .bg(rgb(0xf1f5f9))
                                    .border_1()
                                    .border_color(rgb(0xcbd5e1))
                                    .text_color(rgb(0x1e293b))
                                    .text_size(px(if id == "sov" { 9. } else { 11. }))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .child(code),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label),
                            )
                            .when(self.config.language == id, |d| {
                                d.border_color(rgb(accent))
                                    .child(icon("check", 20.).text_color(rgb(accent)))
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.config.language = id.into();
                                this.sync_theme(w, cx);
                                cx.notify();
                            })),
                    );
                }
                content = content.child(languages);
            }
            2 => {
                let mut preview = self
                    .surface()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .rounded(px(16.))
                    .min_h(px(140.))
                    .mt(px(16.))
                    .gap(px(12.))
                    .p(px(24.))
                    .bg(rgb(if p.name == "Gruvbox Light" {
                        p.hover
                    } else {
                        p.background
                    }));
                for (width, opacity, color) in
                    [(0.6, 0.8, accent), (0.85, 0.2, p.text), (0.4, 0.1, p.text)]
                {
                    preview = preview.child(
                        div()
                            .w(relative(width))
                            .h(px(12.))
                            .rounded(px(6.))
                            .bg(rgb(color))
                            .opacity(opacity),
                    );
                }
                content = content
                    .child(setting("settings.theme", "settings.subtitle", "theme"))
                    .child(preview);
            }
            _ => {
                content = content.child(
                    column()
                        .gap(px(12.))
                        .child(setting(
                            "onboarding.terminalFontLabel",
                            "settings.terminalFontDesc",
                            "terminalFontName",
                        ))
                        .child(setting(
                            "onboarding.terminalFontSizeLabel",
                            "settings.terminalFontSizeDesc",
                            "terminalFontSize",
                        ))
                        .child(setting(
                            "onboarding.quickCopyPaste",
                            "onboarding.quickCopyPasteDesc",
                            "enableTerminalContextMenu",
                        ))
                        .child(
                            div()
                                .text_size(px(self.small_font(2.)))
                                .opacity(0.6)
                                .child(self.t("onboarding.previewLabel")),
                        )
                        .child(
                            self.surface()
                                .rounded(px(12.))
                                .min_h(px(80.))
                                .p(px(16.))
                                .bg(rgb(0))
                                .text_color(rgb(0xffffff))
                                .font_family(self.config.terminal_font_name.clone())
                                .text_size(px(self.config.terminal_font_size.clamp(8, 32) as f32))
                                .line_height(relative(1.))
                                .child(
                                    row()
                                        .child(div().text_color(rgb(0x10b981)).child("user@yassh"))
                                        .child(":")
                                        .child(div().text_color(rgb(0x3b82f6)).child("~"))
                                        .child("$ ls -la"),
                                )
                                .child(
                                    div()
                                        .mt(px(4.))
                                        .opacity(0.8)
                                        .child(self.t("onboarding.previewText")),
                                ),
                        ),
                );
            }
        }
        let actions = row()
            .gap(px(12.))
            .pt(px(16.))
            .when(step > 1, |d| {
                d.child(
                    self.button("back", icon("chevron-left", 20.), false)
                        .flex_1()
                        .h(px(50.))
                        .child(self.t("onboarding.back"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.page = Page::Welcome(step - 1);
                            cx.notify();
                        })),
                )
            })
            .child(
                self.button(
                    "next",
                    self.t(if step == 3 {
                        "onboarding.finish"
                    } else {
                        "onboarding.next"
                    }),
                    true,
                )
                .flex_1()
                .flex_grow(2.)
                .h(px(50.))
                .child(icon(if step == 3 { "check" } else { "chevron-right" }, 20.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if step < 3 {
                        this.page = Page::Welcome(step + 1);
                    } else {
                        this.config.is_onboarding_completed = true;
                        this.save_preferences(cx);
                        this.page = Page::Home;
                    }
                    cx.notify();
                })),
            );
        let card = self
            .surface()
            .max_w(px(680.))
            .w_full()
            .mx_auto()
            .p(px(32.))
            .pt(px(24.))
            .pb(px(28.))
            .rounded(px(24.))
            .shadow_xl()
            .child(
                center()
                    .size(px(44.))
                    .rounded(px(12.))
                    .mx_auto()
                    .mb(px(12.))
                    .bg(linear_gradient(
                        135.,
                        linear_color_stop(rgb(accent), 0.),
                        linear_color_stop(rgb(0x3b82f6), 1.),
                    ))
                    .text_color(rgb(0xffffff))
                    .child(icon("sparkles", 22.)),
            )
            .child(
                div()
                    .text_center()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .text_size(px(self.font() + 8.))
                    .line_height(relative(1.2))
                    .mb(px(4.))
                    .child(self.t("onboarding.title")),
            )
            .child(
                div()
                    .text_center()
                    .opacity(0.6)
                    .mb(px(14.))
                    .child(self.t("onboarding.subtitle")),
            )
            .child(progress)
            .child(content)
            .child(actions);
        div().flex_1().min_h_0().child(
            div()
                .size_full()
                .overflow_y_scrollbar()
                .id(("welcome", step as usize))
                .child(
                    column()
                        .min_h_full()
                        .p(px(20.))
                        .justify_center()
                        .child(card.flex_none()),
                ),
        )
    }
}
