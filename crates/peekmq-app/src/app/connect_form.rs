//! Connecting: the form, the saved connections above it, and keeping a
//! connection once it has worked. Passwords only ever go to the system
//! keychain.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::Input,
    notification::Notification,
    v_flex,
};
use gpui_kit::*;
use peekmq_core::ConnectionProfile;
use rust_i18n::t;

use super::{Link, Page, PeekMq, labeled};
use crate::error_text;
use crate::store::SavedConnection;

/// A connection to keep as soon as the broker accepts it.
pub(super) struct PendingSave {
    connection: SavedConnection,
    password: String,
    window: AnyWindowHandle,
}

/// What the connect form is filled with.
pub(super) struct FormValues {
    pub name: String,
    pub save: bool,
    pub save_password: bool,
    pub profile: ConnectionProfile,
}

impl PeekMq {
    pub(super) fn fill_form(
        &mut self,
        values: FormValues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_connection = values.save;
        self.save_password = values.save_password;
        self.connect_note = None;
        for (input, value) in [
            (&self.connection_name, values.name),
            (&self.url, values.profile.url),
            (&self.username, values.profile.username),
            (&self.amqp, values.profile.amqp),
            (&self.password, values.profile.password),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    fn form_profile(&self, cx: &App) -> ConnectionProfile {
        ConnectionProfile {
            url: self.url.read(cx).value().to_string(),
            username: self.username.read(cx).value().to_string(),
            password: self.password.read(cx).value().to_string(),
            amqp: self.amqp.read(cx).value().trim().to_string(),
        }
    }

    pub(super) fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profile = self.form_profile(cx);
        self._password_load = None;
        self.connect_note = None;
        // Told now rather than when a stream or Watch live needs it.
        if let Err(err) = profile.amqp_address() {
            self.link = Link::Failed(error_text(&err));
            cx.notify();
            return;
        }
        self.pending_save = match (self.save_connection, profile.address()) {
            (true, Ok(address)) => Some(PendingSave {
                connection: SavedConnection {
                    name: self.connection_name.read(cx).value().trim().to_string(),
                    address,
                    username: profile.username.clone(),
                    amqp: profile.amqp.clone(),
                    password_stored: self.save_password,
                },
                password: profile.password.clone(),
                window: window.window_handle(),
            }),
            _ => None,
        };
        self.profile = Some(profile.clone());
        self.snapshot = None;
        self.metric_cards.update(cx, |cards, cx| {
            cards.set_profile(Some(profile.clone()), cx);
        });
        self.link = Link::Connecting;
        self.dead_letters.update(cx, |page, cx| {
            page.set_profile(Some(profile.clone()), cx);
        });
        self.routing.update(cx, |page, cx| {
            page.set_profile(Some(profile.clone()), cx);
        });
        self.access.update(cx, |access, cx| {
            access.set_profile(Some(profile), cx);
            if self.page == Page::Admin {
                access.load(cx);
            }
        });
        self.start_polling(cx);
    }

    /// Keeps the connection that just worked, if the user asked for it.
    pub(super) fn save_pending(&mut self, cx: &mut Context<Self>) {
        let Some(PendingSave {
            mut connection,
            password,
            window,
        }) = self.pending_save.take()
        else {
            return;
        };
        let key = connection.keychain_key();
        let wants_password = connection.password_stored;
        let was_stored = self
            .store
            .connections
            .iter()
            .any(|c| c.is_same(&connection) && c.password_stored);
        // Until the keychain has the password, the file must not claim it.
        connection.password_stored = false;
        self.store.remember(connection.clone());
        self.save_store();

        if wants_password {
            let write = cx.write_credentials(&key, &connection.username, password.as_bytes());
            cx.spawn(async move |this, cx| {
                let result = write.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(()) => {
                        // Forgotten in the meantime: do not bring it back.
                        let saved = this
                            .store
                            .connections
                            .iter_mut()
                            .find(|c| c.is_same(&connection));
                        match saved {
                            Some(saved) => {
                                saved.password_stored = true;
                                this.save_store();
                            }
                            None => cx.delete_credentials(&key).detach(),
                        }
                    }
                    Err(err) => {
                        let text = t!("connect.keychain_failed", reason = err).to_string();
                        cx.defer(move |cx| {
                            let _ = window.update(cx, |_, window, cx| {
                                window.push_notification(Notification::warning(text), cx)
                            });
                        });
                    }
                });
            })
            .detach();
        } else if was_stored {
            cx.delete_credentials(&key).detach();
        }
    }

    /// Fills the form from a saved connection and connects when its password
    /// is in the keychain; otherwise asks for the password.
    pub(super) fn open_saved(
        &mut self,
        saved: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fill_form(
            FormValues {
                name: saved.name.clone(),
                save: true,
                save_password: saved.password_stored,
                profile: ConnectionProfile {
                    url: saved.address.clone(),
                    username: saved.username.clone(),
                    password: String::new(),
                    amqp: saved.amqp.clone(),
                },
            },
            window,
            cx,
        );
        if !saved.password_stored {
            self.password
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        let read = cx.read_credentials(&saved.keychain_key());
        // Replaced when another connection is picked meanwhile.
        self._password_load = Some(cx.spawn_in(window, async move |this, cx| {
            let password = match read.await {
                Ok(Some((_, bytes))) => String::from_utf8(bytes).map_err(|_| None),
                Ok(None) => Err(None),
                Err(err) => Err(Some(err.to_string())),
            };
            let _ = this.update_in(cx, |this, window, cx| match password {
                Ok(password) => {
                    this.password
                        .update(cx, |input, cx| input.set_value(password, window, cx));
                    this.connect(window, cx);
                }
                Err(reason) => {
                    this.connect_note = Some(match reason {
                        Some(reason) => t!("connect.keychain_unreadable", reason = reason).into(),
                        None => t!("connect.password_missing").into(),
                    });
                    this.password
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn confirm_forget(
        &mut self,
        saved: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = t!("connect.forget_title", name = saved.label()).to_string();
        let description = t!("connect.forget_description").to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, saved) = (view.clone(), saved.clone());
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("connect.forget_ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.store.forget(&saved);
                        this.forget_opened(Some(saved.clone()));
                        this.save_store();
                        if saved.password_stored {
                            cx.delete_credentials(&saved.keychain_key()).detach();
                        }
                        cx.notify();
                    });
                    true
                })
        });
    }

    fn render_saved(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.store.connections.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let busy = matches!(self.link, Link::Connecting);
        let rows = self
            .store
            .connections
            .iter()
            .enumerate()
            .map(|(ix, saved)| {
                let detail = match saved.name.is_empty() {
                    true => saved.username.clone(),
                    false => format!("{} · {}", saved.username, saved.address),
                };
                let (open, forget) = (saved.clone(), saved.clone());
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.background)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(saved.label().to_string()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(detail),
                            ),
                    )
                    .child(
                        Button::new(("open-saved", ix))
                            .label(t!("connect.connect"))
                            .small()
                            .outline()
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_saved(open.clone(), window, cx)
                            })),
                    )
                    .child(
                        Button::new(("forget-saved", ix))
                            .label("✕")
                            .xsmall()
                            .ghost()
                            .tooltip(t!("connect.forget_tooltip"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_forget(forget.clone(), window, cx)
                            })),
                    )
            });
        Some(
            v_flex()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("connect.saved")),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    pub(super) fn render_connect_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let saved = self.render_saved(cx);
        let theme = cx.theme();
        let connecting = matches!(self.link, Link::Connecting);
        let error = match &self.link {
            Link::Failed(err) => Some(t!("connect.failed", reason = err).to_string()),
            _ => None,
        };
        let card = v_flex()
            .w(px(420.))
            .gap_3()
            .p_6()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.4))
            .children(saved.map(|saved| div().pb_3().child(saved)))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("connect.title")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    // Up here a note is seen even when the form scrolls.
                    .child(match &self.connect_note {
                        Some(note) => note.clone(),
                        None => t!("connect.subtitle").into(),
                    }),
            )
            .child(labeled(
                t!("connect.address"),
                Input::new(&self.url).aria_label(t!("connect.address")),
            ))
            .child(labeled(
                t!("connect.username"),
                Input::new(&self.username).aria_label(t!("connect.username")),
            ))
            .child(labeled(
                t!("connect.password"),
                Input::new(&self.password)
                    .mask_toggle()
                    .aria_label(t!("connect.password")),
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(labeled(
                        t!("connect.amqp"),
                        Input::new(&self.amqp).aria_label(t!("connect.amqp")),
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("connect.amqp_hint")),
                    ),
            )
            .child(
                Checkbox::new("save-connection")
                    .label(t!("connect.save").to_string())
                    .checked(self.save_connection)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.save_connection = *checked;
                        cx.notify();
                    })),
            )
            .children(self.save_connection.then(|| {
                v_flex()
                    .gap_3()
                    .child(
                        Checkbox::new("save-password")
                            .label(t!("connect.save_password").to_string())
                            .checked(self.save_password)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.save_password = *checked;
                                cx.notify();
                            })),
                    )
                    .child(labeled(
                        t!("connect.name"),
                        Input::new(&self.connection_name).aria_label(t!("connect.name")),
                    ))
            }))
            .children(error.map(|err| div().text_sm().text_color(theme.danger).child(err)))
            .child(
                Button::new("connect")
                    .primary()
                    .label(if connecting {
                        t!("connect.connecting")
                    } else {
                        t!("connect.connect")
                    })
                    .loading(connecting)
                    .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
            );
        // Anchored at the top like Settings, so it does not jump as it grows.
        div()
            .id("connect-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(v_flex().items_center().py_6().child(card))
    }
}
