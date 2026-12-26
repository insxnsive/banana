//! Spotify refuses the sign-in while Banana runs: what the page is told, and what stays as it was.

use super::*;

const ARTIST: &str = "spotify:artist:0OdUWJ0sBjDrqHygGUXeCF";

/// Signed in at first, and plays. It answers the searches "refused", "busy", "away" and "broken" with an error, and every
/// artist page with `signedOut`. `later` is what it says of its account from the second question on, or nothing at all.
fn spotify(message: &Value, later: Option<bool>) -> Vec<Value> {
    let id = &message["id"];
    let error = |code: &str| vec![json!({"type": "error", "id": id, "code": code})];
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["search", "browse", "account", "play"]})],
        Some("account") => {
            let first = id.as_u64() == Some(1);
            let signed_in = if first { Some(true) } else { later };
            signed_in
                .map(|signed_in| json!({"type": "account", "id": id, "signedIn": signed_in}))
                .into_iter()
                .collect()
        }
        Some("artist") => error("signedOut"),
        Some("search") => match message["query"].as_str() {
            Some("refused") => error("signedOut"),
            Some("busy") => error("rateLimited"),
            Some("away") => error("offline"),
            Some("broken") => error("failed"),
            _ => player(message),
        },
        _ => player(message),
    }
}

/// As Spotify's add-on does it: it forgets a refused sign-in, and says so when asked.
fn forgets_it(message: &Value) -> Vec<Value> {
    spotify(message, Some(false))
}

fn keeps_it(message: &Value) -> Vec<Value> {
    spotify(message, Some(true))
}

fn says_nothing(message: &Value) -> Vec<Value> {
    spotify(message, None)
}

fn search(harness: &mut Harness, query_id: u32, query: &str) {
    let out = harness.request(AddonRequest::Search {
        query_id,
        source: "spotify".into(),
        query: query.into(),
    });
    assert!(out.is_empty(), "{query}: {out:?}");
}

/// Whether search `query_id` failed, and why.
fn failure(out: &[Outbound], query_id: u32) -> Option<Option<BrowseProblem>> {
    out.iter().find_map(|message| match message {
        Outbound::ProviderSearchResults {
            query_id: id,
            failed: true,
            problem,
            ..
        } if *id == query_id => Some(*problem),
        _ => None,
    })
}

/// The account in each `addons` message, in order.
fn accounts(out: &[Outbound]) -> Vec<AccountState> {
    out.iter()
        .filter_map(|message| account_of(std::slice::from_ref(message), SPOTIFY_ADDON))
        .map(|account| account.state)
        .collect()
}

/// What still comes in the next moment.
fn rest(harness: &mut Harness) -> Vec<Outbound> {
    let mut out = Vec::new();
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(200)) {
        out.extend(harness.addons.event(event, harness.now));
    }
    out
}

fn questions(harness: &Harness) -> usize {
    let actions = harness.spy.account_actions.lock().unwrap();
    assert!(actions.iter().all(|action| action == "status"));
    actions.len()
}

#[test]
fn a_sign_in_refused_in_the_middle_reaches_the_page_once_and_the_song_plays_on() {
    let (mut harness, window) = loaded("refused", forgets_it, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Started { entry: ENTRY() })
    });
    assert_eq!(questions(&harness), 1);

    // Every call is refused from now on, and two of them are out at once.
    search(&mut harness, 2, "refused");
    harness.request(AddonRequest::Artist {
        query_id: 3,
        source: "spotify".into(),
        target: ARTIST.into(),
        shelf: false,
    });
    let mut out = harness.until(|out| accounts(out).contains(&AccountState::SignedOut));
    out.extend(rest(&mut harness));
    assert_eq!(failure(&out, 2), Some(Some(BrowseProblem::SignedOut)));
    assert_eq!(accounts(&out), [AccountState::SignedOut], "said once");
    let account = account_of(&out, SPOTIFY_ADDON).unwrap();
    assert_eq!((account.problem, account.url.as_ref()), (None, None));
    assert_eq!(questions(&harness), 2);

    // Later refusals change nothing more, and nothing more is asked.
    search(&mut harness, 4, "refused");
    let out = rest(&mut harness);
    assert_eq!(failure(&out, 4), Some(Some(BrowseProblem::SignedOut)));
    assert_eq!(accounts(&out), []);
    assert_eq!(questions(&harness), 2);

    // The song never stopped: it can still be paused.
    let reports = harness.addons.take_reports();
    assert!(
        !reports.iter().any(|report| matches!(
            report,
            PlayerReport::Failed { .. } | PlayerReport::Ended { .. } | PlayerReport::Paused { .. }
        )),
        "{reports:?}"
    );
    command(&mut harness, PlayerCommand::Pause);
    reports_until(&mut harness, |reports| {
        reports
            .iter()
            .any(|report| matches!(report, PlayerReport::Paused { .. }))
    });
}

fn refuses_to_play(message: &Value) -> Vec<Value> {
    if message["type"] == "play" {
        return vec![json!({"type": "error", "id": message["id"], "code": "signedOut"})];
    }
    forgets_it(message)
}

#[test]
fn a_song_that_is_refused_settles_the_account_too() {
    let (mut harness, window) = loaded("refused-play", refuses_to_play, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    let mut out = harness.until(|out| accounts(out).contains(&AccountState::SignedOut));
    out.extend(rest(&mut harness));
    assert_eq!(accounts(&out), [AccountState::SignedOut], "said once");
    assert_eq!(questions(&harness), 2);
    assert!(
        harness
            .addons
            .take_reports()
            .contains(&PlayerReport::Failed {
                entry: ENTRY(),
                reason: UnavailableReason::AddonUnavailable,
            })
    );
}

/// Refuses a play, says it is signed in when asked, and then refuses the same play once more, every time.
fn refuses_an_old_play_again(message: &Value) -> Vec<Value> {
    thread_local! {
        static PLAY: std::cell::RefCell<Value> = const { std::cell::RefCell::new(Value::Null) };
    }
    let refusal = |id: &Value| json!({"type": "error", "id": id, "code": "signedOut"});
    if message["type"] == "play" {
        PLAY.set(message["id"].clone());
        return vec![refusal(&message["id"])];
    }
    let mut answers = keeps_it(message);
    let play = PLAY.with_borrow(Value::clone);
    if message["type"] == "account" && !play.is_null() {
        answers.push(refusal(&play));
    }
    answers
}

#[test]
fn an_add_on_that_refuses_an_old_song_after_every_answer_is_asked_once_in_a_while() {
    let (mut harness, window) = loaded("refused-round", refuses_an_old_play_again, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    for asked in [2, 3] {
        let out = rest(&mut harness);
        assert_eq!(accounts(&out), [AccountState::SignedIn], "said once");
        assert_eq!(questions(&harness), asked);
        // Not before the pause is over.
        harness.now += DOUBT_PAUSE - Duration::from_millis(1);
        harness.addons.tick(harness.now);
        assert_eq!(accounts(&rest(&mut harness)), []);
        assert_eq!(questions(&harness), asked);
        harness.now += Duration::from_millis(1);
        harness.addons.tick(harness.now);
    }
}

#[test]
fn a_hiccup_or_a_slow_down_says_nothing_about_the_sign_in() {
    let (mut harness, _) = loaded("refused-hiccup", forgets_it, true);
    for (query_id, query, why) in [
        (2, "away", Some(BrowseProblem::Offline)),
        (3, "broken", None),
        (4, "busy", Some(BrowseProblem::RateLimited)),
    ] {
        search(&mut harness, query_id, query);
        let out = rest(&mut harness);
        assert_eq!(failure(&out, query_id), Some(why), "{query}");
        assert_eq!(accounts(&out), [], "{query}");
    }
    assert_eq!(questions(&harness), 1, "only the one at the start");
    assert!(harness.addons.spotify_on());
}

#[test]
fn an_add_on_that_is_still_signed_in_or_does_not_say_stays_signed_in() {
    let (mut harness, _) = loaded("refused-kept", keeps_it, true);
    for query_id in [2, 3] {
        search(&mut harness, query_id, "refused");
        if query_id == 3 {
            // Refused again at once: the next question waits its turn.
            assert_eq!(accounts(&rest(&mut harness)), []);
            harness.now += DOUBT_PAUSE;
            assert_eq!(accounts(&harness.addons.tick(harness.now)), []);
        }
        // The page hears it although nothing changed: its line for the search depends on it.
        let out = harness.until(|out| !accounts(out).is_empty());
        assert_eq!(accounts(&out), [AccountState::SignedIn]);
    }
    assert_eq!(questions(&harness), 3);

    let (mut harness, _) = loaded("refused-silent", says_nothing, true);
    search(&mut harness, 2, "refused");
    let out = rest(&mut harness);
    assert_eq!(failure(&out, 2), Some(Some(BrowseProblem::SignedOut)));
    assert_eq!(accounts(&out), []);
    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    assert_eq!(accounts(&out), [AccountState::SignedIn]);
}
