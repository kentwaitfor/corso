//! Where the program with the pages comes from when it is not with the app, and how a newer one takes its place.

use std::rc::Rc;
use std::time::Duration;

use async_channel::Receiver;
use corso_browser::Trouble;
use corso_browser_link::Ask;
use gpui::{App, Context, Task};

use crate::tabs::{BrowserEvent, BrowserTabs};

/// Knows where the program can be downloaded.
pub trait Supply {
    /// What there is that is newer than what is here. The error is for people.
    fn look(&self, cx: &mut App) -> Task<Result<Option<Rc<dyn Download>>, String>>;
}

/// A program that can be downloaded.
pub trait Download {
    /// How many bytes there are to load.
    fn bytes(&self) -> u64;

    /// It stops when nobody has the receiver any more.
    fn start(&self, cx: &mut App) -> Receiver<Arrives>;
}

/// How far a download is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arrives {
    Bytes(u64),
    /// All of it is here, and it is checked and unpacked.
    Unpacks,
    /// The next start takes it. Nothing comes after this.
    Ready,
    /// The reason is for people. Nothing comes after this either.
    Failed(String),
}

/// How often to look for a newer one. Each can close a hole that somebody already uses.
const DAY: Duration = Duration::from_hours(24);

/// What is known about downloads.
#[derive(Clone)]
pub(crate) enum Stock {
    Unknown,
    Looking,
    /// There is nothing for this app and this system.
    Nothing,
    Unreachable(String),
    Offered(Rc<dyn Download>),
    Arriving {
        of: Rc<dyn Download>,
        arrived: u64,
    },
    Unpacking,
    /// It can be tried again.
    Failed(String, Rc<dyn Download>),
}

pub(crate) struct Supplies {
    from: Option<Rc<dyn Supply>>,
    pub(crate) stock: Stock,
    /// A newer program is here than the one that runs.
    has_newer: bool,
    /// The one that runs was asked to leave, so that the newer one can come.
    is_renewing: bool,
    work: Task<()>,
    _days: Task<()>,
}

impl Default for Supplies {
    fn default() -> Self {
        Self {
            from: None,
            stock: Stock::Unknown,
            has_newer: false,
            is_renewing: false,
            work: Task::ready(()),
            _days: Task::ready(()),
        }
    }
}

impl BrowserTabs {
    /// Lets people download the program if it is missing. From then on, newer ones come by themselves.
    pub fn set_supply(&mut self, supply: Box<dyn Supply>, cx: &mut Context<Self>) {
        self.supplies.from = Some(supply.into());
        self.supplies._days = cx.spawn(async move |tabs, cx| {
            loop {
                cx.background_executor().timer(DAY).await;
                let renew = |tabs: &mut Self, cx: &mut Context<Self>| {
                    if tabs.pages.is_running() {
                        tabs.look_for_newer(cx);
                    }
                };
                if tabs.update(cx, renew).is_err() {
                    return;
                }
            }
        });
    }

    /// Whether there is something to say about a download instead of a file's source.
    pub(crate) const fn has_download(&self) -> bool {
        matches!(
            self.supplies.stock,
            Stock::Offered(_) | Stock::Arriving { .. } | Stock::Unpacking | Stock::Failed(..)
        )
    }

    pub(crate) const fn has_newer(&self) -> bool {
        self.supplies.has_newer
    }

    const fn is_loading(&self) -> bool {
        matches!(
            self.supplies.stock,
            Stock::Looking | Stock::Arriving { .. } | Stock::Unpacking
        )
    }

    /// The program is not on this computer.
    pub(crate) fn look_for_download(&mut self, cx: &mut Context<Self>) {
        if !self.is_loading() {
            self.ask_supply(|_, _| {}, cx);
        }
    }

    /// The program runs, and nobody has to be asked again for a newer one.
    pub(crate) fn look_for_newer(&mut self, cx: &mut Context<Self>) {
        if !self.is_loading() && !self.supplies.has_newer {
            self.ask_supply(Self::download, cx);
        }
    }

    fn ask_supply(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.supplies.from.clone() else {
            return;
        };
        self.supplies.stock = Stock::Looking;
        let found = from.look(cx);
        self.supplies.work = cx.spawn(async move |tabs, cx| {
            let found = found.await;
            let _ = tabs.update(cx, |tabs, cx| {
                let (stock, is_offered) = match found {
                    Ok(Some(download)) => (Stock::Offered(download), true),
                    Ok(None) => (Stock::Nothing, false),
                    Err(why) => {
                        eprintln!("Nobody knows whether there is a newer browser: {why}");
                        (Stock::Unreachable(why), false)
                    }
                };
                tabs.supplies.stock = stock;
                if is_offered {
                    then(tabs, cx);
                    // Files that show their source can show this instead.
                    cx.refresh_windows();
                }
                tabs.stock_changed(cx);
            });
        });
        self.stock_changed(cx);
    }

    /// Loads what is offered. A program that runs goes on until somebody starts the new one.
    pub(crate) fn download(&mut self, cx: &mut Context<Self>) {
        let (Stock::Offered(of) | Stock::Failed(_, of)) = self.supplies.stock.clone() else {
            return;
        };
        let arrives = of.start(cx);
        self.supplies.stock = Stock::Arriving { of, arrived: 0 };
        self.supplies.work = cx.spawn(async move |tabs, cx| {
            while let Ok(step) = arrives.recv().await {
                if tabs.update(cx, |tabs, cx| tabs.arrives(step, cx)).is_err() {
                    return;
                }
            }
        });
        self.stock_changed(cx);
    }

    fn arrives(&mut self, step: Arrives, cx: &mut Context<Self>) {
        let of = match &self.supplies.stock {
            Stock::Arriving { of, .. } => Some(of.clone()),
            _ => None,
        };
        self.supplies.stock = match (step, of) {
            (Arrives::Bytes(arrived), Some(of)) => Stock::Arriving { of, arrived },
            (Arrives::Bytes(_), None) => return,
            (Arrives::Unpacks, _) => Stock::Unpacking,
            (Arrives::Failed(why), of) => {
                eprintln!("The browser was not downloaded: {why}");
                // What failed after that is looked for again.
                of.map_or(Stock::Unreachable(why.clone()), |of| Stock::Failed(why, of))
            }
            (Arrives::Ready, _) => {
                if self.pages.is_running() {
                    self.supplies.has_newer = true;
                } else if self.trouble() == Some(Trouble::Missing) {
                    self.supplies.stock = Stock::Unknown;
                    self.start_again(cx);
                }
                Stock::Unknown
            }
        };
        self.stock_changed(cx);
    }

    /// Nothing of it stays.
    pub(crate) fn cancel_download(&mut self, cx: &mut Context<Self>) {
        if let Stock::Arriving { of, .. } = &self.supplies.stock {
            self.supplies.stock = Stock::Offered(of.clone());
            self.supplies.work = Task::ready(());
            self.stock_changed(cx);
        }
    }

    /// Ends the program that runs and starts the newer one. Only one at a time can use what pages have kept.
    pub(crate) fn renew(&mut self, cx: &mut Context<Self>) {
        self.supplies.is_renewing = true;
        self.pages.ask_program(&Ask::Quit);
        cx.notify();
    }

    /// The program is gone.
    pub(crate) fn left(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.supplies.is_renewing) && self.trouble() == Some(Trouble::Gone) {
            self.start_again(cx);
        }
    }

    /// Whichever starts is the newest that is here.
    pub(crate) fn started(&mut self, cx: &mut Context<Self>) {
        self.supplies.has_newer = false;
        self.look_for_newer(cx);
    }

    fn stock_changed(&self, cx: &mut Context<Self>) {
        cx.emit(BrowserEvent::Supply);
        cx.notify();
    }
}
