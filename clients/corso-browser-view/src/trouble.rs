//! What stands in the place of the page when there cannot be one.

use corso_browser::Trouble;
use corso_ui::font::line_height;
use corso_ui::layout::Sizing;
use corso_ui::names::{Name, Named};
use corso_ui::text_button::{Look, TextButton};
use corso_ui::theme::ActiveTheme;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, FontWeight, Role, SharedString, Window, div, px, relative};

use crate::names;
use crate::pane::BrowserPane;
use crate::supply::Stock;
use crate::tabs::BrowserTabs;

type Act = fn(&mut BrowserTabs, &mut Context<BrowserTabs>);

/// A title and what a person can do about it.
struct Notice {
    title: &'static str,
    text: SharedString,
    button: Option<(Name, &'static str, Act)>,
    /// From nothing to one.
    progress: Option<f32>,
}

impl Notice {
    fn new(title: &'static str, text: impl Into<SharedString>) -> Self {
        Self {
            title,
            text: text.into(),
            button: None,
            progress: None,
        }
    }

    fn button(mut self, name: Name, label: &'static str, act: Act) -> Self {
        self.button = Some((name, label, act));
        self
    }

    fn of(trouble: Option<Trouble>, stock: &Stock) -> Self {
        let again = |notice: Self| {
            notice.button(names::START_AGAIN, "Start again", BrowserTabs::start_again)
        };
        match trouble {
            // Paseo's words for its web page. This is one, too, or a phone.
            None => Self::new(
                "Browser is desktop-only",
                "Open this workspace in the desktop app to use the built-in browser.",
            ),
            Some(Trouble::Missing) => Self::missing(stock).unwrap_or_else(|| {
                again(Self::new(
                    "The browser is missing",
                    "Web pages need a program that is not on this computer.",
                ))
            }),
            Some(Trouble::NoSandbox) => again(Self::new(
                "The browser cannot run safely here",
                "This system does not let the browser keep web pages away from your files, so it stays closed.",
            )),
            Some(Trouble::Gone) => again(Self::new(
                "The browser stopped",
                "Your tabs are still here.",
            )),
        }
    }

    /// `None` if there is nothing to download.
    fn missing(stock: &Stock) -> Option<Self> {
        Some(match stock {
            Stock::Unknown | Stock::Nothing => return None,
            Stock::Looking => Self::new("The browser is missing", "Looking for a download..."),
            Stock::Unreachable(why) => Self::new(
                "The browser is missing",
                format!("It could not be downloaded: {why}"),
            )
            .button(names::START_AGAIN, "Try again", BrowserTabs::start_again),
            Stock::Offered(of) => Self::new(
                "The browser is a download of its own",
                format!(
                    "Web pages are shown with Chromium. It is {} MB, comes from the releases of Corso on GitHub, and \
                     updates itself from then on.",
                    megabytes(of.bytes())
                ),
            )
            .button(names::DOWNLOAD, "Download", BrowserTabs::download),
            Stock::Arriving { of, arrived } => {
                let text = format!("{} of {} MB", megabytes(*arrived), megabytes(of.bytes()));
                let mut notice = Self::new("Downloading the browser", text).button(
                    names::CANCEL_DOWNLOAD,
                    "Cancel",
                    BrowserTabs::cancel_download,
                );
                #[expect(clippy::cast_precision_loss, reason = "It is only as wide as a bar")]
                let part = *arrived as f32 / of.bytes().max(1) as f32;
                notice.progress = Some(part.min(1.));
                notice
            }
            Stock::Unpacking => {
                let mut notice = Self::new("Installing the browser", "This takes a moment.");
                notice.progress = Some(1.);
                notice
            }
            Stock::Failed(why, _) => {
                Self::new("The browser was not downloaded", why.clone()).button(
                    names::DOWNLOAD,
                    "Try again",
                    BrowserTabs::download,
                )
            }
        })
    }
}

const fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

impl BrowserPane {
    /// `None` is for an app without a browser.
    pub(crate) fn notice(
        &self,
        trouble: Option<Trouble>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let notice = Notice::of(trouble, &self.tabs.read(cx).supplies.stock);
        let button = notice
            .button
            .map(|(name, label, act)| self.acts(name, label, act, window, cx));
        let bar = notice.progress.map(|part| {
            div()
                .named(names::PROGRESS)
                .w(px(240.))
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(theme.colors.surface2)
                .child(
                    div()
                        .h_full()
                        .w(relative(part))
                        .rounded_full()
                        .bg(theme.colors.accent),
                )
        });
        div()
            .named(names::TROUBLE)
            .role(Role::Label)
            .aria_label(format!("{}. {}", notice.title, notice.text))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p(px(24.))
            .text_center()
            .child(
                div()
                    .text_size(theme.font_sizes.base)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.colors.foreground)
                    .child(notice.title),
            )
            .child(
                div()
                    .max_w(px(420.))
                    .text_size(theme.font_sizes.sm)
                    .text_color(theme.colors.foreground_muted)
                    .child(notice.text),
            )
            .children(bar)
            .children(button)
            .into_any_element()
    }

    fn acts(
        &self,
        name: Name,
        label: &'static str,
        act: Act,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let tabs = self.tabs.clone();
        TextButton::new(name, label, Look::Outlined)
            .small()
            .draw(Sizing::Pointer, window, cx)
            .on_click(Box::new(move |_, _, cx| tabs.update(cx, act)))
            .into_any_element()
    }

    /// Says under the bar that a newer browser is here. It starts only when the person wants, because all pages load
    /// again.
    pub(crate) fn newer(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.tabs.read(cx).has_newer() {
            return None;
        }
        let theme = cx.theme();
        let (size, text) = (theme.font_sizes.sm, "A newer browser is ready.");
        let row = div()
            .named(names::NEWER)
            .role(Role::Label)
            .aria_label(text)
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .bg(theme.colors.surface0)
            .border_b_1()
            .border_color(theme.colors.border)
            .text_size(size)
            .line_height(line_height(size, window))
            .text_color(theme.colors.foreground_muted)
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(self.acts(
                names::RENEW,
                "Restart browser",
                BrowserTabs::renew,
                window,
                cx,
            ));
        Some(row.into_any_element())
    }
}
