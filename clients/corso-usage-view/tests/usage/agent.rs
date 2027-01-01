//! The usage of an agent's account in the details about it.

use corso_ui::hover_card::Around;
use corso_usage_view::Account;

use super::*;

const LOGIN: Option<&str> = Some("login");

fn account(agent: &str, scope: Option<&str>) -> Option<Account> {
    Some(Account {
        host: FIRST.into(),
        agent: agent.into(),
        scope: scope.map(Into::into),
    })
}

fn of_agent(agent: &str, is_forced: bool) -> Wanted {
    Wanted {
        which: Which::OfAgent(agent.into()),
        is_forced,
    }
}

/// What the hosts were asked since the last time.
fn asked(on: &Try) -> Vec<Wanted> {
    let asked = on.daemons.asked.take();
    asked.into_iter().map(|(_, wanted)| wanted).collect()
}

fn message(on: &mut Try) -> Option<String> {
    let heard = on.driver.heard(&names::MESSAGE)?;
    heard.label.or(heard.value)
}

fn is_there(on: &mut Try, id: &str) -> bool {
    !on.cards(&[id]).is_empty()
}

#[test]
fn it_is_asked_for_when_it_opens_and_is_there_at_once_the_next_time() {
    let mut on = Try::open(DESK, Daemons::new(&[claude()]));
    asked(&on);
    on.daemons.is_held.set(true);
    on.show_agent(account("a", LOGIN), Around::Card);
    assert_eq!(asked(&on), [of_agent("a", false)]);
    assert!(on.sees(&names::MESSAGE) && !is_there(&mut on, "claude:default"));
    on.daemons.is_held.set(false);
    on.settle();
    assert!(!on.sees(&names::MESSAGE) && is_there(&mut on, "claude:default"));
    // Its rows can't be pinned here.
    let row = window_pin("claude", "weekly");
    assert_eq!(on.driver.heard(&row).and_then(|heard| heard.is_on), None);

    on.show_agent(None, Around::Card);
    on.daemons.is_held.set(true);
    on.show_agent(account("a", LOGIN), Around::Card);
    assert!(is_there(&mut on, "claude:default"));
    assert_eq!(asked(&on), [of_agent("a", false)]);
    // Another account has nothing to do with it.
    on.show_agent(account("a", Some("other")), Around::Card);
    assert!(!is_there(&mut on, "claude:default"));
}

#[test]
fn without_a_name_for_the_account_nothing_is_kept() {
    let mut on = Try::open(DESK, Daemons::new(&[claude()]));
    on.show_agent(account("a", None), Around::Card);
    on.settle();
    assert!(is_there(&mut on, "claude:default"));
    on.show_agent(None, Around::Card);
    on.settle();
    on.daemons.is_held.set(true);
    on.show_agent(account("a", None), Around::Card);
    assert!(!is_there(&mut on, "claude:default"));
}

#[test]
fn a_failure_hides_what_came_before_and_is_not_tried_again() {
    let daemons = Daemons::new(&[claude()]);
    let mut on = Try::open(DESK, daemons.clone());
    daemons.told_before.replace(vec![claude()]);
    daemons.fail(Some("No such agent"));
    asked(&on);
    on.show_agent(account("a", LOGIN), Around::Card);
    on.settle();
    on.driver.wait(MINUTE / 6);
    assert_eq!(asked(&on), [of_agent("a", false)]);
    assert!(on.sees(&names::MESSAGE) && !is_there(&mut on, "claude:default"));
    if let Some(told) = message(&mut on) {
        assert_eq!(told, "Unable to load usage: No such agent");
    }
}

#[test]
fn an_agent_without_an_account_and_a_host_that_is_off_show_nothing() {
    let daemons = Daemons::new(&[]);
    let mut on = Try::open(DESK, daemons.clone());
    on.show_agent(account("a", LOGIN), Around::Card);
    on.settle();
    assert!(!on.sees(&names::MESSAGE));
    asked(&on);
    daemons.set_setting(Setting {
        is_on: Some(false),
        ..ON
    });
    on.settle();
    on.show_agent(account("b", LOGIN), Around::Card);
    on.settle();
    assert_eq!(asked(&on), []);
}

#[test]
fn one_report_is_looked_up_again_and_news_come_by_themselves() {
    let daemons = Daemons::new(&[weekly("claude:default", "Claude", 10)]);
    let mut on = Try::open(DESK, daemons.clone());
    on.show_agent(account("a", LOGIN), Around::Card);
    on.settle();
    asked(&on);
    daemons.tell(FIRST, &[weekly("claude:default", "Claude", 20)]);
    on.click(&names::refresh(&id("claude:default")));
    assert_eq!(asked(&on), [of_agent("a", true)]);
    assert!(is_there(&mut on, "claude:default"));
    daemons.fail(Some("No answer"));
    on.click(&names::refresh(&id("claude:default")));
    assert!(on.sees(&names::REFRESH_TROUBLE));
    on.push(&weekly("claude:default", "Claude", 30));
    assert!(is_there(&mut on, "claude:default"));
}

#[test]
fn only_the_sheet_of_a_phone_has_a_button_for_it() {
    let mut on = Try::open(PHONE, Daemons::new(&[claude()]));
    let refresh = names::refresh(&id("claude:default"));
    on.show_agent(account("a", LOGIN), Around::Card);
    on.settle();
    assert!(is_there(&mut on, "claude:default") && !on.sees(&refresh));
    assert!(on.sees(&names::FRESHNESS));
    on.show_agent(account("a", LOGIN), Around::Sheet);
    on.settle();
    assert!(on.sees(&refresh));
}
