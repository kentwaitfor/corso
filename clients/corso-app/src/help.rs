//! The menus for help in the sidebar. The report about the app and the notes about each release open
//! over its window.

use std::rc::Rc;

use corso_help_view::{Diagnostics, HelpButton, ListedHost, News, ReleaseNotes, Wish, names};
use corso_settings_view::Choices;
use corso_shortcuts::Action;
use corso_ui::shell::{Asked, Menus, Shell};
use corso_ui::shortcuts;
use gpui::prelude::*;
use gpui::{App, Entity, Task, WeakEntity, Window};

use crate::daemon::{Daemons, report};
use crate::host_list;

/// Paseo's, because this app follows its versions and has no releases of its own yet.
const CHANGELOG: &str = "https://raw.githubusercontent.com/getpaseo/paseo/main/CHANGELOG.md";

/// Puts the menus into the sidebar, and opens the report when the user asks for it.
pub(crate) fn follow(
    shell: &Entity<Shell>,
    choices: &Entity<Choices>,
    daemons: &Entity<Daemons>,
    window: &mut Window,
    cx: &mut App,
) {
    let notes = cx.new(|_| ReleaseNotes::new(Rc::new(load_changelog)));
    let footer = cx.new(HelpButton::in_footer);
    let rest = cx.new(HelpButton::in_full_footer);
    let phone = cx.new(HelpButton::on_phone);
    let [hosts, phone_hosts] = host_list::buttons(shell, daemons, window, cx);
    let menus = Menus {
        hosts: Some(hosts.into()),
        phone_hosts: Some(phone_hosts.into()),
        help: Some(footer.clone().into()),
        rest: Some(HelpButton::rest_of_footer(&rest)),
        more: Some(phone.clone().into()),
    };
    shell.update(cx, |shell, cx| shell.show_menus(menus, cx));

    for button in [footer, rest, phone] {
        let parts = (daemons.clone(), notes.clone());
        hear(shell.downgrade(), &button, parts, window, cx);
        show_hosts(&button, daemons, cx);
        show_usage(&button, choices, cx);
        // The shell keeps the buttons.
        let button = button.downgrade();
        let shown = button.clone();
        cx.observe(daemons, move |daemons, cx| {
            if let Some(button) = shown.upgrade() {
                show_hosts(&button, &daemons, cx);
            }
        })
        .detach();
        cx.observe(choices, move |choices, cx| {
            if let Some(button) = button.upgrade() {
                show_usage(&button, &choices, cx);
            }
        })
        .detach();
    }

    let daemons = daemons.clone();
    window
        .subscribe(
            shell,
            cx,
            move |shell, asked: &Asked, window, cx| match asked {
                Asked::Diagnostics => open_report(&shell, &daemons, window, cx),
                Asked::News => open_news(&shell, &notes, window, cx),
                _ => {}
            },
        )
        .detach();
}

fn hear(
    shell: WeakEntity<Shell>,
    button: &Entity<HelpButton>,
    (daemons, notes): (Entity<Daemons>, Entity<ReleaseNotes>),
    window: &mut Window,
    cx: &mut App,
) {
    let (list, known) = (shell.clone(), daemons.clone());
    let of_hosts = move |wish: host_list::Wish, window: &mut Window, cx: &mut App| {
        if let Some(shell) = list.upgrade() {
            wish.fulfill(&shell, &known, window, cx);
        }
    };
    window
        .subscribe(button, cx, move |_, wish, window, cx| match wish {
            Wish::Diagnostics => {
                if let Some(shell) = shell.upgrade() {
                    open_report(&shell, &daemons, window, cx);
                }
            }
            Wish::News => {
                if let Some(shell) = shell.upgrade() {
                    open_news(&shell, &notes, window, cx);
                }
            }
            Wish::AddProject => {
                let _ = shell.update(cx, |_, cx| cx.emit(Asked::AddProject));
            }
            Wish::Settings => {
                let _ = shell.update(cx, |_, cx| cx.emit(Asked::OpenSettings));
            }
            Wish::Shortcuts => {
                // Without the shell there is nothing left to show them in.
                let _ = shell.update(cx, |shell, cx| shell.toggle_shortcuts(window, cx));
            }
            Wish::Archived => {
                shortcuts::run(Action::ShowArchived, window, cx);
            }
            Wish::Usage => {
                let _ = shell.update(cx, |_, cx| cx.emit(Asked::Usage));
            }
            Wish::OpenHost(id) => of_hosts(host_list::Wish::Open(id.clone()), window, cx),
            Wish::AddHost => of_hosts(host_list::Wish::Add, window, cx),
            Wish::ManageHosts => of_hosts(host_list::Wish::Manage, window, cx),
            // There is nothing yet that could open.
            Wish::Schedules => {}
        })
        .detach();
}

fn show_hosts(button: &Entity<HelpButton>, daemons: &Entity<Daemons>, cx: &mut App) {
    let versions = daemons.read(cx).versions(cx);
    let listed = daemons.read(cx).listed(cx).into_iter();
    let listed = listed.map(|host| ListedHost {
        id: host.id,
        label: host.label,
        machine: host.icon,
        reach: host.link,
    });
    let listed = listed.collect();
    button.update(cx, |button, cx| {
        button.show_hosts(versions, cx);
        button.list_hosts(listed, cx);
    });
}

fn show_usage(button: &Entity<HelpButton>, choices: &Entity<Choices>, cx: &mut App) {
    let has_usage = choices.read(cx).settings().sidebar_footer.shows_usage();
    button.update(cx, |button, cx| button.show_usage(has_usage, cx));
}

fn open_news(
    shell: &Entity<Shell>,
    notes: &Entity<ReleaseNotes>,
    window: &mut Window,
    cx: &mut App,
) {
    let news = cx.new(|cx| News::new(notes.clone(), env!("CARGO_PKG_VERSION"), cx));
    shell.update(cx, |shell, cx| {
        shell.open_sheet(names::NEWS, news, window, cx);
    });
}

/// Not through a daemon: the notes are about the app, and are there without any.
fn load_changelog(cx: &mut App) -> Task<Option<String>> {
    let loading = corso_network::load(CHANGELOG);
    cx.spawn(async move |_| String::from_utf8(loading.await.ok()?).ok())
}

fn open_report(
    shell: &Entity<Shell>,
    daemons: &Entity<Daemons>,
    window: &mut Window,
    cx: &mut App,
) {
    let collect = report::collect(daemons);
    let report = cx.new(|cx| Diagnostics::new(collect, cx));
    shell.update(cx, |shell, cx| {
        shell.open_sheet(names::DIAGNOSTICS, report, window, cx);
    });
}
