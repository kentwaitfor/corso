//! The app is started while it runs. The running app hears of it, and the new one ends.

use std::path::Path;
use std::time::Duration;
use std::{env, thread};

use corso_second_start::{Launch, Turn, starts_alone};
use gpui::App;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{links, say, windows};

/// The running app may just be starting or ending.
const PATIENCE: Duration = Duration::from_secs(10);

/// Gives the later starts to an app that goes on. `None` if this one ends.
///
/// Only apps with the same folder meet, so Paseo's never does.
pub(crate) fn meet(folder: Option<&Path>) -> Option<UnboundedReceiver<Launch>> {
    let (tell, starts) = unbounded_channel();
    let is_alone = env::var("PASEO_DISABLE_SINGLE_INSTANCE_LOCK");
    let Some(folder) = folder.filter(|_| !starts_alone(is_alone.ok().as_deref())) else {
        return Some(starts);
    };
    match corso_second_start::start(folder, &launch(), PATIENCE) {
        Ok(Turn::First(first)) => {
            thread::spawn(move || {
                // It has to be kept until the app ends, so this does not stop when nobody listens.
                loop {
                    match first.next() {
                        Ok(launch) => pass(&tell, launch),
                        Err(why) => {
                            say(&format!("The app no longer hears of other starts: {why}"));
                            thread::park();
                        }
                    }
                }
            });
        }
        Ok(Turn::HandedOver) => return None,
        Ok(Turn::Unanswered(why)) => {
            say(&format!("The app runs already and does not answer: {why}"));
            return None;
        }
        Err(why) => say(&format!(
            "The app can't tell whether it runs already: {why}"
        )),
    }
    Some(starts)
}

/// The app may be closing.
fn pass(tell: &UnboundedSender<Launch>, launch: Launch) {
    drop(tell.send(launch));
}

/// What this app was started with.
pub(crate) fn launch() -> Launch {
    let mut arguments = env::args_os()
        .skip(1)
        .filter_map(|one| one.into_string().ok());
    arguments
        .find(|argument| links::read(argument).is_some())
        .map_or_else(|| Launch::read(env::args_os().skip(1)), Launch::with_link)
}

/// Opens another window after each later start, as in Paseo. A link goes to one that is there.
pub(crate) fn follow(mut starts: UnboundedReceiver<Launch>, cx: &App) {
    cx.spawn(async move |cx| {
        while let Some(launch) = starts.recv().await {
            cx.update(|cx| match launch.link().and_then(links::read) {
                Some(to) => links::go(to, cx),
                None => windows::open_beside(launch.folder().map(Into::into), cx),
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::windows::tests::{open as open_window, start};

    #[test]
    fn a_later_start_opens_a_window_and_follows_a_link() {
        let mut app = TestAppContext::single();
        let kept = start(&mut app);
        let (tell, starts) = unbounded_channel();
        app.update(|cx| {
            cx.set_global(kept.clone());
            follow(starts, cx);
        });
        let (window, daemons) = open_window(&kept, &mut app);
        tell.send(Launch::default()).unwrap();
        app.run_until_parked();
        let opened = app.windows();
        assert_eq!(opened.len(), 2);
        for other in opened.into_iter().filter(|other| *other != window) {
            other
                .update(&mut app, |_, window, _| window.remove_window())
                .unwrap();
        }
        app.run_until_parked();

        tell.send(Launch::with_link("corso://settings".into()))
            .unwrap();
        app.run_until_parked();
        let state = daemons
            .read_with(&app, |daemons, cx| daemons.link_state(cx))
            .unwrap();
        assert_eq!(state, (true, None));
    }
}
