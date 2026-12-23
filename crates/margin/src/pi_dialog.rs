//! The Set up Pi dialog: install Pi, then connect it with ChatGPT or an API key.
//!
//! The dialog is a view over [`PiSetup`]. The service's [`PiState`] decides the step; the dialog
//! adds only what the service does not know: whether the person chose "Use an API key", the
//! provider tab and the values typed in the fields. Closing the dialog while Pi downloads or
//! signs in stops that work.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
    px,
};
use gpui_component::input::{Input, InputState};

use crate::pi_setup::{KeyChoice, KeyFormat, PiSetup, PiState, Secret};
use crate::theme::{self, Tokens};

/// Where the dialog was opened, so focus goes back there when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Chat,
    Settings,
    FirstLaunch,
}

pub enum PiDialogEvent {
    Close,
}

/// The tab of the API key step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    OpenAi,
    Anthropic,
    Custom,
}

/// What the dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Start,
    Installing,
    InstallFailed,
    Choose,
    SigningIn,
    Key,
    Done,
}

const WIDTH: f32 = 400.;
/// The shortest card, as in the designs: the steps without a form are 278 points high.
const MIN_HEIGHT: f32 = 276.;
const OPENAI_ENDPOINT: &str = "https://api.openai.com/v1";
const ANTHROPIC_ENDPOINT: &str = "https://api.anthropic.com";

pub struct PiDialog {
    focus: FocusHandle,
    setup: Entity<PiSetup>,
    origin: Origin,
    /// The person chose "Use an API key" and has not gone back.
    key_form: bool,
    provider: Provider,
    format: KeyFormat,
    endpoint: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    _observe: Subscription,
}

impl EventEmitter<PiDialogEvent> for PiDialog {}

impl Focusable for PiDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PiDialog {
    pub fn new(
        setup: Entity<PiSetup>,
        origin: Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: &'static str, masked: bool, window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let endpoint = input("https://llm.example.com/v1", false, window, cx);
        let model = input("my-model", false, window, cx);
        let key = input("Paste your key", true, window, cx);
        let observe = cx.observe(&setup, |_, _, cx| cx.notify());
        Self {
            focus: cx.focus_handle(),
            setup,
            origin,
            key_form: false,
            provider: Provider::OpenAi,
            format: KeyFormat::OpenAi,
            endpoint,
            model,
            key,
            _observe: observe,
        }
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// The step shown now.
    pub fn step(&self, cx: &App) -> Step {
        match self.setup.read(cx).state() {
            PiState::NotInstalled => Step::Start,
            PiState::Installing { .. } => Step::Installing,
            PiState::InstallFailed { .. } => Step::InstallFailed,
            PiState::Installed if self.key_form => Step::Key,
            PiState::Installed => Step::Choose,
            PiState::SigningIn { .. } => Step::SigningIn,
            PiState::Connecting if self.key_form => Step::Key,
            PiState::Connecting => Step::SigningIn,
            PiState::KeyNotAccepted { .. } => Step::Key,
            PiState::ConnectFailed { .. } if self.key_form => Step::Key,
            PiState::ConnectFailed { .. } => Step::Choose,
            PiState::Ready => Step::Done,
        }
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Whether "Connect" can be pressed: every field the provider needs has a value.
    pub fn can_connect(&self, cx: &App) -> bool {
        if matches!(self.setup.read(cx).state(), PiState::Connecting) {
            return false;
        }
        let filled = |input: &Entity<InputState>| !input.read(cx).value().trim().is_empty();
        match self.provider {
            Provider::OpenAi | Provider::Anthropic => filled(&self.key),
            Provider::Custom => filled(&self.endpoint) && filled(&self.model) && filled(&self.key),
        }
    }

    pub fn set_provider(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.provider = provider;
        cx.notify();
    }

    pub fn set_format(&mut self, format: KeyFormat, cx: &mut Context<Self>) {
        self.format = format;
        cx.notify();
    }

    /// Fills the key step's fields, for tests and captures.
    pub fn fill(
        &mut self,
        endpoint: &str,
        model: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (state, value) in [
            (&self.endpoint, endpoint),
            (&self.model, model),
            (&self.key, key),
        ] {
            state.update(cx, |state, cx| {
                state.set_value(value.to_string(), window, cx)
            });
        }
        cx.notify();
    }

    pub fn endpoint_value(&self, cx: &App) -> String {
        self.endpoint.read(cx).value().to_string()
    }

    pub fn model_value(&self, cx: &App) -> String {
        self.model.read(cx).value().to_string()
    }

    pub fn key_is_empty(&self, cx: &App) -> bool {
        self.key.read(cx).value().is_empty()
    }

    // Actions.

    pub fn install(&mut self, cx: &mut Context<Self>) {
        self.setup.update(cx, |setup, cx| setup.install(cx));
    }

    pub fn choose_chatgpt(&mut self, cx: &mut Context<Self>) {
        self.setup.update(cx, |setup, cx| setup.sign_in_chatgpt(cx));
    }

    pub fn choose_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.key_form = true;
        self.key.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Leaves the sign-in, the key form or an error for the choice of how to connect.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.key_form = false;
        self.setup.update(cx, |setup, cx| setup.back(cx));
        self.key
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        cx.notify();
    }

    /// Stops the download and shows the first step again.
    pub fn cancel_install(&mut self, cx: &mut Context<Self>) {
        self.setup.update(cx, |setup, cx| setup.cancel(cx));
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if !self.can_connect(cx) {
            return;
        }
        let key = Secret::new(self.key.read(cx).value().trim().to_string());
        let choice = match self.provider {
            Provider::OpenAi => KeyChoice::OpenAi { key },
            Provider::Anthropic => KeyChoice::Anthropic { key },
            Provider::Custom => KeyChoice::Custom {
                endpoint: self.endpoint.read(cx).value().trim().to_string(),
                format: self.format,
                model: self.model.read(cx).value().trim().to_string(),
                key,
            },
        };
        self.setup
            .update(cx, |setup, cx| setup.connect_key(choice, cx));
    }

    /// Closes the dialog. Work still running for it stops: a download is cancelled and its files
    /// removed, a sign-in is dropped.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only running work needs stopping. Other steps keep their state.
        self.setup.update(cx, |setup, cx| {
            if matches!(
                setup.state(),
                PiState::Installing { .. } | PiState::SigningIn { .. } | PiState::Connecting
            ) {
                setup.cancel(cx);
            }
        });
        // The key is not kept once the dialog is gone.
        self.key
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        cx.emit(PiDialogEvent::Close);
    }

    // Drawing.

    fn button(
        id: &'static str,
        label: &'static str,
        primary: bool,
        enabled: bool,
        t: &Tokens,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = if primary {
            t.accent.opacity(0.85)
        } else {
            t.fill_strong.opacity(1.5)
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .h(px(26.))
            .px(px(10.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .when(primary, |this| this.bg(t.accent).text_color(gpui::white()))
            .when(!primary, |this| this.bg(t.fill_strong).text_color(t.text))
            .when(!enabled, |this| this.bg(t.fill_strong).text_color(t.text_3))
            .when(enabled, |this| {
                this.cursor_pointer().hover(move |s| s.bg(hover))
            })
            .child(label)
    }

    fn badge(t: &Tokens) -> impl IntoElement {
        let badge = crate::agents::badge_for("pi");
        div()
            .size(px(40.))
            .rounded(px(10.))
            .bg(badge.color)
            .when(t.is_dark(), |this| {
                this.border_1().border_color(gpui::white().opacity(0.12))
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(21.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(badge.glyph)
    }

    fn title(text: &'static str) -> gpui::Div {
        div()
            .text_size(px(15.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text)
    }

    fn lead(text: impl Into<gpui::SharedString>, t: &Tokens) -> gpui::Div {
        div()
            .max_w(px(336.))
            .text_center()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text_2)
            .child(text.into())
    }

    /// An icon, a title, a line of text and the buttons, centred.
    fn centred(
        &self,
        title: &'static str,
        lead: impl Into<gpui::SharedString>,
        buttons: Vec<AnyElement>,
        note: Option<String>,
        t: &Tokens,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .min_h(px(MIN_HEIGHT))
            .py(px(37.))
            .px(px(32.))
            .child(Self::badge(t))
            .child(div().mt(px(14.)).child(Self::title(title)))
            .child(div().mt(px(4.)).child(Self::lead(lead, t)))
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .children(buttons),
            )
            .when_some(note, |this, note| {
                this.child(
                    div()
                        .mt(px(16.))
                        .text_size(px(12.5))
                        .line_height(px(16.))
                        .text_color(t.text_2)
                        .child(note),
                )
            })
    }

    fn render_start(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        let size = self
            .setup
            .read(cx)
            .download_bytes()
            .map(|bytes| format!("The download is about {}.", megabytes(bytes)));
        self.centred(
            "Set up Pi",
            "Pi is a free coding agent for Margin's chat. You connect it to your ChatGPT account or to an API key.",
            vec![
                Self::button("pi-install", "Download and install Pi", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
                    .into_any_element(),
                Self::button("pi-not-now", "Not now", false, true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .into_any_element(),
            ],
            size,
            t,
        )
    }

    fn render_installing(
        &self,
        done: u64,
        total: u64,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let fraction = if total == 0 {
            0.
        } else {
            (done as f32 / total as f32).clamp(0., 1.)
        };
        let bar = div()
            .id("pi-progress")
            .debug_selector(|| "pi-progress".into())
            .w(px(220.))
            .h(px(4.))
            .rounded(px(2.))
            .bg(t.fill_strong)
            .child(
                div()
                    .h_full()
                    .w(px(220. * fraction))
                    .rounded(px(2.))
                    .bg(t.accent),
            );
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .min_h(px(MIN_HEIGHT))
            .py(px(37.))
            .px(px(32.))
            .child(Self::badge(t))
            .child(div().mt(px(14.)).child(Self::title("Installing Pi")))
            .child(
                div()
                    .mt(px(4.))
                    .child(Self::lead("Next, you connect it to a model.", t)),
            )
            .child(div().mt(px(16.)).child(bar))
            .child(
                div().mt(px(16.)).child(
                    Self::button("pi-cancel", "Cancel", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_install(cx))),
                ),
            )
    }

    fn render_failed(&self, reason: String, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        self.centred(
            "Pi could not be installed",
            reason,
            vec![
                Self::button("pi-try-again", "Try again", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
                    .into_any_element(),
                Self::button("pi-close", "Close", false, true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .into_any_element(),
            ],
            None,
            t,
        )
    }

    fn option(
        id: &'static str,
        title: &'static str,
        text: &'static str,
        t: &Tokens,
    ) -> gpui::Stateful<gpui::Div> {
        let hover = t.fill;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .border_1()
            .border_color(t.border_strong)
            .bg(t.bg_editor)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(
                div()
                    .flex_1()
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(t.text_2)
                            .child(text),
                    ),
            )
            .child(
                div()
                    .text_size(px(18.))
                    .text_color(t.text_3)
                    .child("\u{203a}"),
            )
    }

    fn render_choose(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        let error = match self.setup.read(cx).state() {
            PiState::ConnectFailed { message } => Some(message.clone()),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .min_h(px(MIN_HEIGHT))
            .py(px(37.))
            .px(px(32.))
            .child(Self::title("Connect Pi"))
            .child(div().mt(px(4.)).child(Self::lead(
                "Pi is installed. Choose how it reaches a model.",
                t,
            )))
            .child(
                div()
                    .mt(px(20.))
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        Self::option(
                            "pi-chatgpt",
                            "Sign in with ChatGPT",
                            "Use your OpenAI account. Opens your browser.",
                            t,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.choose_chatgpt(cx))),
                    )
                    .child(
                        Self::option(
                            "pi-api-key",
                            "Use an API key",
                            "OpenAI, Anthropic or your own endpoint.",
                            t,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.choose_key(window, cx))),
                    ),
            )
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .mt(px(12.))
                        .w_full()
                        .text_size(px(12.5))
                        .line_height(px(16.))
                        .text_color(t.danger)
                        .child(error),
                )
            })
    }

    fn render_signing_in(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        let has_page = matches!(
            self.setup.read(cx).state(),
            PiState::SigningIn { url: Some(_) }
        );
        self.centred(
            "Continue in your browser",
            "Sign in to OpenAI on the page that opened. This window continues when you are done.",
            vec![
                Self::button("pi-open-page", "Open the page again", false, has_page, t)
                    .when(has_page, |this| {
                        this.on_click(cx.listener(|this, _, _, cx| {
                            this.setup.read(cx).open_sign_in_page();
                        }))
                    })
                    .into_any_element(),
                Self::button("pi-back", "Back", false, true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))
                    .into_any_element(),
            ],
            None,
            t,
        )
    }

    /// A segmented control, as in Settings › Appearance.
    fn segments<const N: usize>(
        id: &'static str,
        items: [(&'static str, bool); N],
        t: &Tokens,
        on_pick: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .w_full()
            .p(px(2.))
            .flex()
            .rounded(px(8.))
            .bg(t.fill_strong)
            .children(items.into_iter().enumerate().map(|(ix, (label, on))| {
                let pick = on_pick.clone();
                div()
                    .id((id, ix))
                    .debug_selector(move || format!("{id}-{ix}"))
                    .flex_1()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .when(on, |this| this.bg(t.accent).text_color(gpui::white()))
                    .child(label)
                    .on_click(move |_, window, cx| pick(ix, window, cx))
            }))
    }

    fn locked(text: &'static str, t: &Tokens) -> gpui::Stateful<gpui::Div> {
        div()
            .id("pi-endpoint-locked")
            .debug_selector(|| "pi-endpoint-locked".into())
            .w_full()
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .bg(t.fill_strong)
            .text_size(px(13.))
            .text_color(t.text_3)
            .child(text)
    }

    fn render_key(&self, window: &Window, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        let (state, busy) = {
            let setup = self.setup.read(cx);
            (
                setup.state().clone(),
                matches!(setup.state(), PiState::Connecting),
            )
        };
        let error = match &state {
            PiState::KeyNotAccepted { message } | PiState::ConnectFailed { message } => {
                Some(message.clone())
            }
            _ => None,
        };
        let enabled = self.can_connect(cx);
        let view = cx.entity().downgrade();
        let provider_tabs = {
            let view = view.clone();
            Self::segments(
                "pi-provider",
                [
                    ("OpenAI", self.provider == Provider::OpenAi),
                    ("Anthropic", self.provider == Provider::Anthropic),
                    ("Custom", self.provider == Provider::Custom),
                ],
                t,
                move |ix, _, cx| {
                    let provider = [Provider::OpenAi, Provider::Anthropic, Provider::Custom][ix];
                    view.update(cx, |this, cx| this.set_provider(provider, cx))
                        .ok();
                },
            )
        };
        let format_tabs = {
            let view = view.clone();
            Self::segments(
                "pi-format",
                [
                    ("OpenAI", self.format == KeyFormat::OpenAi),
                    ("Anthropic", self.format == KeyFormat::Anthropic),
                ],
                t,
                move |ix, _, cx| {
                    let format = [KeyFormat::OpenAi, KeyFormat::Anthropic][ix];
                    view.update(cx, |this, cx| this.set_format(format, cx)).ok();
                },
            )
        };
        let field = |label: &'static str, body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_color(t.text_2).child(label))
                .child(body)
        };
        let custom = self.provider == Provider::Custom;
        // The boxes are drawn here, so a refused key has a red border and no focus ring.
        let boxed = |state: &Entity<InputState>, invalid: bool| {
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            div()
                .h(px(28.))
                .px(px(2.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(if invalid {
                    t.danger
                } else if focused {
                    t.accent
                } else {
                    t.border_strong
                })
                .bg(t.bg_editor)
                .child(
                    div()
                        .w_full()
                        .child(Input::new(state).appearance(false).text_size(px(13.))),
                )
                .into_any_element()
        };
        let key_input = boxed(&self.key, error.is_some());
        let hint = match &error {
            Some(error) => div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(t.danger)
                .child(error.clone()),
            None => div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(t.text_2)
                .child("Pi saves the key on this Mac and sends it only to this endpoint."),
        };
        div()
            .flex()
            .flex_col()
            .pt(px(44.))
            .pb(px(20.))
            .px(px(32.))
            .gap(px(12.))
            .child(Self::title("Use an API key"))
            .child(provider_tabs)
            .child(field(
                "Endpoint",
                match self.provider {
                    Provider::OpenAi => Self::locked(OPENAI_ENDPOINT, t).into_any_element(),
                    Provider::Anthropic => Self::locked(ANTHROPIC_ENDPOINT, t).into_any_element(),
                    Provider::Custom => boxed(&self.endpoint, false),
                },
            ))
            .when(custom, |this| {
                this.child(field("API format", format_tabs.into_any_element()))
                    .child(field("Model ID", boxed(&self.model, false)))
            })
            .child(field("API key", key_input))
            .child(hint)
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .justify_between()
                    .child(
                        Self::button("pi-back", "Back", false, !busy, t).when(!busy, |this| {
                            this.on_click(cx.listener(|this, _, window, cx| this.back(window, cx)))
                        }),
                    )
                    .child(
                        Self::button(
                            "pi-connect",
                            if busy {
                                "Connecting\u{2026}"
                            } else {
                                "Connect"
                            },
                            true,
                            enabled,
                            t,
                        )
                        .when(!enabled, |this| this.opacity(0.7))
                        .when(enabled, |this| {
                            this.on_click(cx.listener(|this, _, _, cx| this.connect(cx)))
                        }),
                    ),
            )
    }

    fn render_done(&self, t: &Tokens, cx: &mut Context<Self>) -> gpui::Div {
        self.centred(
            "Pi is ready",
            "Open a file and ask Pi about it in the chat.",
            vec![
                Self::button("pi-done", "Done", true, true, t)
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                    .into_any_element(),
            ],
            None,
            t,
        )
    }
}

/// "50 MB": the size rounded to the nearest 10 MB when it is large, else to a whole MB.
fn megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / 1_000_000.;
    let rounded = if mb >= 20. {
        (mb / 10.).round() * 10.
    } else {
        mb.round().max(1.)
    };
    format!("{rounded} MB")
}

impl Render for PiDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let state = self.setup.read(cx).state().clone();
        let body = match self.step(cx) {
            Step::Start => self.render_start(&t, cx),
            Step::Installing => {
                let (done, total) = match state {
                    PiState::Installing { done, total } => (done, total),
                    _ => (0, 0),
                };
                self.render_installing(done, total, &t, cx)
            }
            Step::InstallFailed => {
                let reason = match state {
                    PiState::InstallFailed { reason } => reason,
                    _ => String::new(),
                };
                self.render_failed(reason, &t, cx)
            }
            Step::Choose => self.render_choose(&t, cx),
            Step::SigningIn => self.render_signing_in(&t, cx),
            Step::Key => self.render_key(window, &t, cx),
            Step::Done => self.render_done(&t, cx),
        };
        let close_color: Hsla = t.text_2;
        let card = div()
            .id("pi-dialog")
            .debug_selector(|| "pi-dialog".into())
            .key_context("PiDialog")
            .track_focus(&self.focus)
            .occlude()
            .relative()
            .w(px(WIDTH))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(14.))
            .shadow(theme::popover_shadow(&t))
            .font_family(t.ui_font.clone())
            .text_color(t.text)
            .text_size(px(13.))
            .line_height(px(18.))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(body)
            .child(
                div()
                    .id("pi-close-x")
                    .debug_selector(|| "pi-close-x".into())
                    .absolute()
                    .top(px(10.))
                    .left(px(10.))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.fill))
                    .text_size(px(14.))
                    .text_color(close_color)
                    .child("\u{2715}")
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            );
        div()
            .id("pi-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::black().opacity(if t.is_dark() { 0.50 } else { 0.28 }))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(card)
    }
}
