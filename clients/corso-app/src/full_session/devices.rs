//! The page with the devices of a daemon: its password, who is connected, and how another one gets in.

use corso_devices::Field;
use corso_devices_view::names;
use corso_settings_view::{HostPage, names as settings};

use super::{Session, open, session};

impl Session {
    /// The devices in the list, by the buttons that show more of them.
    fn devices(&mut self) -> usize {
        let heard = self.driver.everything_heard();
        let is_device =
            |name: &str| name.starts_with("devices-client-") && name.ends_with("-toggle");
        heard.iter().filter(|(name, _)| is_device(name)).count()
    }

    #[track_caller]
    fn until_devices(&mut self, count: usize) {
        self.until(&format!("{count} devices"), |own| own.devices() == count);
    }

    #[track_caller]
    fn fill(&mut self, field: Field, text: &str) {
        self.click(&names::password_field(field));
        self.driver.press("secondary-a");
        self.driver.type_text(text);
    }
}

/// `pair-device-relay` does the part about pairing in the original.
#[test]
#[ignore = "needs the daemon, which the check client-daemon builds"]
fn a_password_keeps_others_out_and_lets_this_app_in_again() {
    session("devices", |app| {
        app.driver.press("secondary-,");
        app.click(&settings::host_page(HostPage::Devices));
        app.until_devices(1);
        app.until_heard("Password, Not set");
        let other = open(app.machine.port());
        app.until_devices(2);

        app.click(&names::PASSWORD);
        app.fill(Field::New, "made-up-1");
        app.fill(Field::Again, "made-up-2");
        app.click(&names::PASSWORD_SUBMIT);
        app.until_there(&names::password_field_problem(Field::Again));
        app.fill(Field::Again, "made-up-1");
        app.click(&names::PASSWORD_SUBMIT);
        app.until_heard("Password set. Disconnected 1 other device.");
        app.until_gone(&names::PASSWORD_SHEET);
        // The daemon tells it, and the other one does not get in again.
        app.until_heard("Password, Set");
        app.until_devices(1);
        drop(other);

        // This app says the password by itself when it comes back.
        app.machine.daemon("restart");
        app.until_there(&names::text("Unable to load devices"));
        app.until_devices(1);

        // The relay is on this machine, where nobody answers. The daemon makes its offer without it.
        app.click(&names::PAIR);
        app.click(&names::RELAY);
        app.click(&names::ENABLE_RELAY);
        app.until_there(&names::CODE);
        app.until_there(&names::PROTECTED);
        app.driver.press("escape");
        app.until_gone(&names::PAIR_SHEET);

        app.click(&names::PASSWORD);
        app.click(&names::PASSWORD_REMOVE);
        app.fill(Field::Current, "made-up-2");
        app.click(&names::PASSWORD_SUBMIT);
        app.until_there(&names::password_field_problem(Field::Current));
        app.fill(Field::Current, "made-up-1");
        app.click(&names::PASSWORD_SUBMIT);
        app.until_heard("Password removed.");
        app.until_heard("Password, Not set");
    });
}
