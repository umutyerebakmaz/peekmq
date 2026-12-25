//! The server menu in the title bar: every saved connection and every server
//! reached since PeekMQ started, one click apart.
//!
//! One server is connected at a time. Switching closes the current connection
//! first, so held messages go back and nothing keeps running unseen.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::*;
use peekmq_core::ConnectionProfile;
use rust_i18n::t;

use super::connect_form::FormValues;
use super::{Link, Page, PeekMq};
use crate::store::SavedConnection;

/// A server the menu offers.
#[derive(Clone, Debug, PartialEq)]
struct Server {
    /// How it is saved, or would be.
    connection: SavedConnection,
    saved: bool,
    /// How it was reached earlier; it opens again without the keychain.
    opened: Option<ConnectionProfile>,
}

impl Server {
    fn label(&self) -> String {
        let c = &self.connection;
        let host = (c.address.split_once("://")).map_or(c.address.as_str(), |(_, host)| host);
        match c.name.is_empty() {
            true => format!("{}@{host}", c.username),
            false => format!("{} · {}@{host}", c.name, c.username),
        }
    }
}

/// `profile` as a connection to compare or save. `None` for an address that
/// cannot be read.
fn unsaved(profile: &ConnectionProfile) -> Option<SavedConnection> {
    Some(SavedConnection {
        name: String::new(),
        address: profile.address().ok()?,
        username: profile.username.clone(),
        amqp: profile.amqp.clone(),
        password_stored: false,
    })
}

/// Saved and opened servers, each once, in an order that does not change with
/// use: named ones first.
fn servers(saved: &[SavedConnection], opened: &[ConnectionProfile]) -> Vec<Server> {
    let mut servers: Vec<Server> = saved
        .iter()
        .map(|connection| Server {
            connection: connection.clone(),
            saved: true,
            opened: None,
        })
        .collect();
    for profile in opened {
        let Some(connection) = unsaved(profile) else {
            continue;
        };
        match (servers.iter_mut()).find(|s| s.connection.is_same(&connection)) {
            Some(server) => server.opened = Some(profile.clone()),
            None => servers.push(Server {
                connection,
                saved: false,
                opened: Some(profile.clone()),
            }),
        }
    }
    servers.sort_by_cached_key(|s| (s.connection.name.is_empty(), s.label().to_lowercase()));
    servers
}

impl PeekMq {
    /// Notes the connected server for the menu, until PeekMQ closes. Its
    /// password stays in memory only.
    pub(super) fn note_opened(&mut self) {
        let Some(profile) = &self.profile else {
            return;
        };
        self.forget_opened(unsaved(profile));
        self.opened.extend(self.profile.clone());
    }

    /// Drops what is kept in memory about a server.
    pub(super) fn forget_opened(&mut self, connection: Option<SavedConnection>) {
        self.opened.retain(|known| {
            !(unsaved(known).zip(connection.as_ref())).is_some_and(|(a, b)| a.is_same(b))
        });
    }

    fn current_server(&self) -> Option<Server> {
        let current = unsaved(self.profile.as_ref()?)?;
        servers(&self.store.connections, self.profile.as_slice())
            .into_iter()
            .find(|s| s.connection.is_same(&current))
    }

    fn switch_to(&mut self, server: Server, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_server();
        let same = current.is_some_and(|c| c.connection.is_same(&server.connection));
        // A failed connection is tried again.
        if same && !matches!(self.link, Link::Failed(_)) {
            return;
        }
        self.leave(cx);
        let Some(profile) = server.opened else {
            self.open_saved(server.connection, window, cx);
            return;
        };
        self.fill_form(
            FormValues {
                name: server.connection.name,
                save: server.saved,
                save_password: server.connection.password_stored,
                profile,
            },
            window,
            cx,
        );
        self.connect(window, cx);
        // It is saved already, with this password or on purpose without it.
        self.pending_save = None;
    }

    fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(cx);
        let blank = ConnectionProfile {
            url: String::new(),
            username: String::new(),
            password: String::new(),
            amqp: String::new(),
        };
        self.fill_form(
            FormValues {
                name: String::new(),
                save: false,
                save_password: true,
                profile: blank,
            },
            window,
            cx,
        );
        self.url.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Disconnects and goes where the connect form, or the next server, shows.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.disconnect(cx);
        if matches!(self.page, Page::Settings | Page::About) {
            self.page = Page::Queues;
        }
    }

    pub(super) fn render_server_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.current_server();
        if current.is_none() && self.store.connections.is_empty() && self.opened.is_empty() {
            return div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(t!("status.not_connected"))
                .into_any_element();
        }
        let label = match &current {
            Some(server) => server.label(),
            None => t!("status.not_connected").into(),
        };
        let view = cx.entity().downgrade();
        // Blocks the title bar beneath, which would drag the window.
        div()
            .id("servers-area")
            .occlude()
            .max_w(px(320.))
            .child(
                Button::new("servers")
                    .label(label)
                    .xsmall()
                    .ghost()
                    .dropdown_caret(true)
                    .tooltip(t!("servers.tooltip"))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        let Some(app) = view.upgrade() else {
                            return menu;
                        };
                        let app = app.read(cx);
                        let known = servers(&app.store.connections, &app.opened);
                        let connected = app.current_server();
                        let menu = known.into_iter().fold(
                            menu.max_h(px(480.)).scrollable(true),
                            |menu, server| {
                                let is_current = connected
                                    .as_ref()
                                    .is_some_and(|c| c.connection.is_same(&server.connection));
                                let view = view.clone();
                                menu.item(
                                    PopupMenuItem::new(server.label())
                                        .checked(is_current)
                                        .on_click(move |_, window, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                this.switch_to(server.clone(), window, cx)
                                            });
                                        }),
                                )
                            },
                        );
                        let (new, leave) = (view.clone(), view.clone());
                        menu.separator()
                            .item(PopupMenuItem::new(t!("servers.new")).on_click(
                                move |_, window, cx| {
                                    let _ =
                                        new.update(cx, |this, cx| this.new_connection(window, cx));
                                },
                            ))
                            .item(
                                PopupMenuItem::new(t!("settings.disconnect"))
                                    .disabled(connected.is_none())
                                    .on_click(move |_, _, cx| {
                                        let _ = leave.update(cx, |this, cx| this.leave(cx));
                                    }),
                            )
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::{Server, servers};
    use crate::store::SavedConnection;
    use peekmq_core::ConnectionProfile;

    fn saved(name: &str, address: &str) -> SavedConnection {
        SavedConnection {
            name: name.into(),
            address: address.into(),
            username: "guest".into(),
            amqp: String::new(),
            password_stored: true,
        }
    }

    fn opened(url: &str, username: &str) -> ConnectionProfile {
        ConnectionProfile {
            url: url.into(),
            username: username.into(),
            password: String::new(),
            amqp: String::new(),
        }
    }

    #[test]
    fn lists_saved_and_opened_servers_once() {
        let list = servers(
            &[
                saved("", "http://b:15672"),
                saved("Staging", "http://s:15672"),
                saved("Production", "https://p:15671"),
            ],
            // Typed without a scheme, or with the API's path: the same server.
            &[
                opened("s:15672/api", "guest"),
                opened("http://s:15672", "admin"),
                opened("ftp://nowhere", "guest"),
            ],
        );
        let labels: Vec<String> = list.iter().map(Server::label).collect();
        assert_eq!(
            labels,
            [
                "Production · guest@p:15671",
                "Staging · guest@s:15672",
                "admin@s:15672",
                "guest@b:15672",
            ]
        );
        let known: Vec<bool> = list.iter().map(|s| s.opened.is_some()).collect();
        assert_eq!(known, [false, true, true, false]);
        let kept: Vec<bool> = list.iter().map(|s| s.saved).collect();
        assert_eq!(kept, [true, true, false, true]);
    }
}
