//! The cases of the original's `daemon-password-form-model.test.ts`.

use corso_devices::{Asked, Failed, Field, PasswordForm, Problem, Step, Typed, done};

fn write(form: &mut PasswordForm, new: &str, again: &str) {
    form.write(Field::New, Typed::new(new));
    form.write(Field::Again, Typed::new(again));
}

fn asked(password: Option<&str>, current: Option<&str>) -> Option<Asked> {
    Some(Asked {
        password: password.map(Typed::new),
        current: current.map(Typed::new),
    })
}

fn refused(code: Option<&str>, message: &str) -> Failed {
    Failed {
        code: code.map(Into::into),
        message: message.into(),
    }
}

#[test]
fn a_new_password_has_a_length_and_is_typed_twice() {
    let mut form = PasswordForm::new(false, false);
    assert_eq!(form.step(), Step::Set);

    write(&mut form, "1234567", "1234567");
    assert_eq!(form.submit(), None);
    assert_eq!(form.problem(Field::New), Some(Problem::TooShort));

    write(&mut form, "12345678", "87654321");
    assert_eq!(form.submit(), None);
    assert_eq!(form.problem(Field::New), None);
    assert_eq!(form.problem(Field::Again), Some(Problem::NotTheSame));

    // Fewer letters than bytes.
    let long = "🔐".repeat(19);
    write(&mut form, &long, &long);
    assert_eq!(form.submit(), None);
    assert_eq!(form.problem(Field::New), Some(Problem::TooLong));

    for right in ["a".repeat(72), "a".repeat(8), "🔐".repeat(4)] {
        write(&mut form, &right, &right);
        assert_eq!(form.submit(), asked(Some(&right), None));
        assert!(form.is_asking());
        assert_eq!(form.submit(), None, "only once");
        form.succeed();
        assert!(!form.is_asking());
    }
}

#[test]
fn a_change_from_afar_needs_the_current_one() {
    let mut form = PasswordForm::new(true, false);
    write(&mut form, "new-secret-123", "new-secret-123");
    assert_eq!(form.submit(), None);
    assert_eq!(form.problem(Field::Current), Some(Problem::NoCurrent));

    form.write(Field::Current, Typed::new("wrong-current"));
    let both = asked(Some("new-secret-123"), Some("wrong-current"));
    assert_eq!(form.submit(), both);
    form.fail(refused(Some("incorrect_password"), "Current is incorrect"));
    assert!(!form.is_asking());
    assert_eq!(form.problem(Field::Current), Some(Problem::WrongCurrent));
    assert_eq!(form.failure(), None);
    assert_eq!(form.typed(Field::New).reveal(), "new-secret-123");
    assert_eq!(form.typed(Field::Again).reveal(), "new-secret-123");

    form.fail(refused(None, "Network timeout"));
    assert_eq!(form.failure(), Some("Network timeout"));
    form.write(Field::Current, Typed::new("other"));
    assert_eq!(form.failure(), None);
}

#[test]
fn a_change_on_the_same_machine_does_not() {
    let mut form = PasswordForm::new(true, true);
    assert_eq!(form.fields(), [Field::New, Field::Again]);
    write(&mut form, "recovered-secret", "recovered-secret");
    assert_eq!(form.submit(), asked(Some("recovered-secret"), None));
}

#[test]
fn removing_takes_the_current_one_along() {
    let mut form = PasswordForm::new(true, false);
    form.write(Field::Current, Typed::new("my-current"));
    form.go_to_remove();
    assert_eq!(form.step(), Step::Remove);
    assert_eq!(form.fields(), [Field::Current]);
    assert_eq!(form.submit(), asked(None, Some("my-current")));
    form.back_to_change();
    assert_eq!(form.step(), Step::Remove, "the daemon was asked");
    form.fail(refused(Some("incorrect_password"), ""));
    assert_eq!(form.problem(Field::Current), Some(Problem::WrongCurrent));
    form.back_to_change();
    assert_eq!(form.step(), Step::Change);
    assert_eq!(form.problem(Field::Current), None);
}

#[test]
fn nothing_shows_what_was_typed() {
    let mut form = PasswordForm::new(true, false);
    form.write(Field::Current, Typed::new("my-current"));
    write(&mut form, "recovered-secret", "recovered-secret");
    let asked = form.submit();
    let shown = format!("{form:?} {asked:?}");
    assert!(!shown.contains("my-current") && !shown.contains("recovered"));
}

#[test]
fn what_it_says_when_it_is_done() {
    assert_eq!(done(Step::Set, 0), "Password set.");
    let one = "Password set. Disconnected 1 other device.";
    assert_eq!(done(Step::Set, 1), one);
    let three = "Password updated. Disconnected 3 other devices.";
    assert_eq!(done(Step::Change, 3), three);
    assert_eq!(done(Step::Remove, 3), "Password removed.");
}
