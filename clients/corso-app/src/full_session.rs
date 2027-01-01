//! The whole app with the port's own daemon, from the first project to a commit. Only the AI service is made up.
//!
//! The original does the same in `packages/app/e2e/browser`, with a browser and its own daemon.

mod changes;
mod chat;
mod connection;
mod devices;
mod line;
mod machine;
mod workspace;

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use corso_chat_view::names as chat_names;
use corso_composer_view::names as composer;
use corso_hosts::{Connection, Direct, Endpoint, Reached, ServerId};
use corso_screens::names as screens;
use corso_setup_view::names as tour;
use corso_ui::driver::Driver;
use corso_ui::names::{self as shell, Name};
use corso_workspaces_view::names as list;
use gpui::{ClipboardItem, TestAppContext, point, px, size};
use tokio::runtime::Runtime;

use line::Line;
use machine::{Machine, SERVER};

/// How long something may take before it counts as missing.
const PATIENCE: Duration = Duration::from_secs(30);

/// Someone at the app, with a daemon that knows no project yet.
struct Session {
    driver: Driver,
    machine: Machine,
    /// Between the two.
    line: Line,
}

/// Each test has a daemon, a folder and an app of its own.
fn session(name: &str, test: impl FnOnce(&mut Session)) {
    let machine = Machine::start(name);
    let line = Line::to(machine.port());
    let network = Runtime::new().unwrap();
    let _inside = network.enter();
    let driver = open(line.port());
    let mut session = Session {
        driver,
        machine,
        line,
    };
    session.skip_tour();
    test(&mut session);
}

/// An app that knows the daemon at this port.
fn open(port: u16) -> Driver {
    let mut app = TestAppContext::single();
    let kept = crate::windows::tests::start(&mut app);
    kept.hosts.update(&mut app, |hosts, cx| {
        let endpoint = Endpoint::read(&format!("127.0.0.1:{port}")).unwrap();
        let reached = Reached {
            server_id: ServerId::new(SERVER).unwrap(),
            label: None,
            connection: Connection::Tcp(Direct {
                endpoint,
                use_tls: false,
            }),
            password: None,
        };
        hosts.change(|hosts, now| hosts.keep(reached, now), cx);
    });
    let (window, _) = crate::windows::tests::open(&kept, &mut app);
    let mut driver = Driver::of(window, &app);
    driver.resize(size(px(1400.), px(900.)));
    driver
}

impl Session {
    /// The daemon is real, so it takes real time.
    #[track_caller]
    fn until(&mut self, what: &str, mut is_so: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.wait();
            if is_so(self) {
                return;
            }
            if Instant::now() > deadline {
                let heard = self.driver.everything_heard();
                let mut heard: Vec<_> = heard
                    .iter()
                    .map(|(name, text)| format!("{name}: {text}"))
                    .collect();
                heard.sort();
                panic!("too late: {what}. There is\n{}", heard.join("\n"));
            }
        }
    }

    /// For what nothing on the screen tells about.
    fn wait_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.wait();
        }
    }

    fn wait(&mut self) {
        let step = Duration::from_millis(16);
        thread::sleep(step);
        self.driver.wait(step);
    }

    #[track_caller]
    fn until_there(&mut self, name: &Name) {
        self.until(name.as_str(), |own| own.driver.find(name).is_some());
    }

    #[track_caller]
    fn until_gone(&mut self, name: &Name) {
        let what = format!("no {}", name.as_str());
        self.until(&what, |own| own.driver.find(name).is_none());
    }

    #[track_caller]
    fn click(&mut self, name: &Name) {
        self.until_there(name);
        self.driver.click(name);
    }

    /// The first of several alike, whose names go on with something that the daemon chose.
    #[track_caller]
    fn one_of(&mut self, start: &str) -> Name {
        let mut found = None;
        self.until(start, |own| {
            found = own.all_of(start).into_iter().next();
            found.is_some()
        });
        found.expect("it was just there")
    }

    fn all_of(&mut self, start: &str) -> Vec<Name> {
        let mut heard = self.driver.everything_heard();
        heard.retain(|(name, _)| name.starts_with(start));
        let parts = heard.iter().filter_map(|(name, _)| name.rsplit_once('-'));
        parts.map(|(kind, id)| Name::of(kind, id)).collect()
    }

    /// Clicks the first element whose name starts so and that a screen reader calls this.
    #[track_caller]
    fn click_called(&mut self, start: &str, label: &str) {
        let mut found = None;
        self.until(&format!("{start} {label}"), |own| {
            let all = own.all_of(start);
            found = all.into_iter().find(|name| own.label(name) == label);
            found.is_some()
        });
        self.click(&found.expect("it was just there"));
    }

    /// What a screen reader says about an element.
    fn label(&mut self, name: &Name) -> String {
        let heard = self.driver.heard(name);
        heard.and_then(|heard| heard.label).unwrap_or_default()
    }

    /// Whether a screen reader says this about anything.
    fn hears(&mut self, text: &str) -> bool {
        let heard = self.driver.everything_heard();
        heard.iter().any(|(_, heard)| heard.contains(text))
    }

    #[track_caller]
    fn until_heard(&mut self, text: &str) {
        self.until(text, |own| own.hears(text));
    }

    /// What is selected, as another app would get it.
    fn copied(&mut self) -> String {
        self.driver
            .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
        self.driver.press("secondary-c");
        let copied = self.driver.update(|_, cx| cx.read_from_clipboard());
        copied.and_then(|item| item.text()).unwrap_or_default()
    }

    /// All that the chat shows, from the upper left to the lower right.
    fn chat(&mut self) -> String {
        let Some(chat) = self.driver.find(&chat_names::CHAT) else {
            return String::new();
        };
        let inside = point(px(20.), px(4.));
        let (from, to) = (chat.origin + inside, chat.bottom_right() - inside);
        self.driver.carry(from, to);
        self.driver.let_go(to);
        self.copied()
    }

    #[track_caller]
    fn until_chat_says(&mut self, text: &str) {
        self.until(text, |own| own.chat().contains(text));
    }

    /// What is written and not sent.
    fn draft(&mut self) -> String {
        self.click(&composer::TEXT);
        self.driver.press("secondary-a");
        self.copied()
    }

    fn write(&mut self, text: &str) {
        self.click(&composer::TEXT);
        self.driver.type_text(text);
    }

    /// Writes to the agent whose chat is open.
    #[track_caller]
    fn send(&mut self, text: &str) {
        self.write(text);
        self.click(&composer::SEND);
    }

    #[track_caller]
    fn open_terminal(&mut self) {
        self.click(&list::NEW_TAB);
        self.click(&list::NEW_TERMINAL);
        self.one_of("workspace-tab-terminal_");
        self.until("the prompt", |own| own.terminal().contains('$'));
    }

    /// Runs a command in the terminal in front.
    fn run(&mut self, command: &str) {
        self.driver.type_text(command);
        self.driver.press("enter");
    }

    /// All that the terminal in front shows, through its menu.
    fn terminal(&mut self) -> String {
        let middle = point(px(600.), px(450.));
        self.driver
            .update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
        for name in [screens::TERMINAL_SELECT_ALL, screens::TERMINAL_COPY] {
            self.driver.right_click_at(middle);
            self.wait();
            if self.driver.find(&name).is_none() {
                return String::new();
            }
            self.driver.click(&name);
        }
        let copied = self.driver.update(|_, cx| cx.read_from_clipboard());
        copied.and_then(|item| item.text()).unwrap_or_default()
    }

    /// A new user is shown around first, once the daemon is there.
    #[track_caller]
    fn skip_tour(&mut self) {
        self.click(&tour::SKIP);
        self.until_gone(&tour::SKIP);
    }

    /// Finds a folder by its path and opens it as a project. Then the page for its first workspace is there.
    #[track_caller]
    fn add_project(&mut self, folder: &Path) {
        self.click(&shell::SIDEBAR_ADD_PROJECT);
        self.click(&list::ADDING_FIELD);
        let path = folder.to_str().unwrap();
        self.driver.type_text(path);
        self.click(&list::adding_folder(path));
        self.click(&list::ADDING_SUBMIT);
        self.until_gone(&list::ADDING);
    }

    /// Fills in the page for a new workspace, up to its first message, and sends that.
    #[track_caller]
    fn start(&mut self, message: &str) {
        self.click(&composer::MODEL);
        self.click(&composer::model("mock", "five-minute-stream"));
        self.until_gone(&composer::MODEL_LIST);
        self.write(message);
        self.click(&composer::CREATE);
        self.until_gone(&composer::CREATE);
        self.one_of("workspace-tab-agent_");
    }

    /// A project with one workspace, in which an agent got this message.
    #[track_caller]
    fn begin(&mut self, message: &str) -> PathBuf {
        let folder = self.machine.repository("alpha");
        self.add_project(&folder);
        self.start(message);
        folder
    }
}
