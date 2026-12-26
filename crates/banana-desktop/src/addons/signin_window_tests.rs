//! The SoundCloud sign-in window flow: an add-on answers `signIn` with `signInWindow: true`, the shell opens Banana's
//! window, and the session it captures reaches the add-on in an `accountToken`. Fake add-ons and a fake session store;
//! no window, no Credential Manager.

use super::*;

const GOOD: &str = "good-session";
const ADDON: &str = SIGN_IN_WINDOW_ADDON;

/// What the fake session store saw.
#[derive(Default)]
struct Kept {
    saved: Option<String>,
    forgets: usize,
    /// Deleting fails, as when Credential Manager refuses or the profile folder is locked.
    stuck: bool,
}

#[derive(Clone, Default)]
struct FakeSessions(Arc<Mutex<Kept>>);

impl FakeSessions {
    fn holding(token: &str) -> Self {
        let sessions = Self::default();
        sessions.0.lock().unwrap().saved = Some(token.to_owned());
        sessions
    }

    fn saved(&self) -> Option<String> {
        self.0.lock().unwrap().saved.clone()
    }

    fn forgets(&self) -> usize {
        self.0.lock().unwrap().forgets
    }

    fn stuck(&self, stuck: bool) {
        self.0.lock().unwrap().stuck = stuck;
    }
}

impl SessionStore for FakeSessions {
    fn save(&mut self, token: &AccountToken) -> io::Result<()> {
        self.0.lock().unwrap().saved = Some(token.expose().to_owned());
        Ok(())
    }

    fn read(&mut self) -> io::Result<Option<AccountToken>> {
        Ok(self.saved().map(AccountToken::new))
    }

    fn forget(&mut self) -> io::Result<()> {
        let mut kept = self.0.lock().unwrap();
        if kept.stuck {
            return Err(io::Error::other("Credential Manager refused"));
        }
        kept.saved = None;
        kept.forgets += 1;
        Ok(())
    }
}

/// Sets the installed manifest version of add-on `id` before it starts.
fn set_version(harness: &Harness, id: &str, version: &str) {
    let path = harness.folder(id).join(MANIFEST_FILE);
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["version"] = json!(version);
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// Signed out, and able to take a session from the window: every account answer says so. A session is good only when
/// it is [`GOOD`].
fn window_flow(message: &Value) -> Vec<Value> {
    let id = message["id"].as_u64().unwrap_or_default();
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "account"]})]
        }
        Some("account") => {
            vec![json!({"type": "account", "id": id, "signedIn": false, "signInWindow": true})]
        }
        Some("accountToken") if message["token"] == GOOD => {
            vec![json!({"type": "account", "id": id, "signedIn": true, "display": "Nate"})]
        }
        Some("accountToken") => vec![json!({"type": "account", "id": id, "signedIn": false})],
        _ => Vec::new(),
    }
}

/// Like [`window_flow`], but the session check never answers.
fn token_never_answered(message: &Value) -> Vec<Value> {
    if message["type"] == "accountToken" {
        return Vec::new();
    }
    window_flow(message)
}

fn account_for<'a>(out: &'a [Outbound], id: &str) -> Option<&'a AccountView> {
    account_of(out, id)
}

/// The add-on `id`, at the first version that reads `signInWindow`, turned on with `sessions`.
fn started(tag: &str, id: &str, behavior: Behavior, sessions: &FakeSessions) -> Harness {
    started_at(tag, id, SIGN_IN_WINDOW_MIN_ADDON, behavior, sessions)
}

fn started_at(
    tag: &str,
    id: &str,
    version: &str,
    behavior: Behavior,
    sessions: &FakeSessions,
) -> Harness {
    started_as(tag, id, version, behavior, sessions, true)
}

/// `release` records the folder as the signed release Banana installed, as the installer does after its checks; false
/// leaves it a folder copied in by hand.
fn started_as(
    tag: &str,
    id: &str,
    version: &str,
    behavior: Behavior,
    sessions: &FakeSessions,
    release: bool,
) -> Harness {
    let source = if id == ADDON { "soundcloud" } else { "other" };
    let mut harness = Harness::new(tag, &[(id, source, behavior)]);
    if id != ADDON {
        harness._scratch.addon(ADDON, "soundcloud");
    }
    set_version(&harness, id, version);
    harness.addons.sessions = Some(Box::new(sessions.clone()));
    harness.addons.start(harness.now);
    if release {
        harness.record_release(id);
    }
    harness.switch(id, true);
    harness
}

fn sign_in(harness: &mut Harness, id: &str) -> Vec<Outbound> {
    harness.request(AddonRequest::Account {
        id: id.into(),
        sign_in: true,
    });
    harness.until(|out| {
        account_for(out, id).is_some_and(|account| {
            account.state == AccountState::SigningIn || account.problem.is_some()
        })
    })
}

/// Lets the answers still on their way arrive, such as the add-on's answer to a sign-out.
fn settle(harness: &mut Harness) {
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(300)) {
        harness.addons.event(event, harness.now);
    }
}

/// The `action` of the last `account` request the add-on read.
fn last_action(harness: &Harness) -> Option<String> {
    harness.spy.account_actions.lock().unwrap().last().cloned()
}

#[test]
fn a_window_sign_in_opens_the_window_hands_over_the_session_and_keeps_it_once_the_add_on_signs_in()
{
    let sessions = FakeSessions::default();
    let mut harness = started("window-sign-in", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    assert_eq!(harness.addons.take_sign_in_window(), None);

    let out = sign_in(&mut harness, ADDON);
    let account = account_for(&out, ADDON).unwrap();
    // No link or code to show, and the page is told the window has it.
    assert_eq!(
        (account.url.as_ref(), account.code.as_ref(), account.window),
        (None, None, true)
    );
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(ADDON.into()))
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // Settings' Open asks for the window again instead of a browser link.
    harness.request(AddonRequest::OpenSignIn {
        id: ADDON.into(),
        auto: false,
    });
    assert_eq!(harness.addons.take_sign_in_link(), None);
    // That only raises the window. One that closed in the meantime must not come back.
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Raise)
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // The window sign-in does not ask the add-on anything while the user signs in.
    assert!(
        harness
            .addons
            .tick(harness.now + SIGN_IN_POLL * 3)
            .is_empty()
    );

    let out = harness
        .addons
        .sign_in_token(ADDON, AccountToken::new(GOOD), harness.now);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.window),
        (AccountState::SigningIn, false)
    );
    let out = harness.until(has_account(AccountState::SignedIn));
    assert_eq!(
        account_for(&out, ADDON)
            .unwrap()
            .display
            .as_ref()
            .map(PlainText::as_str),
        Some("Nate")
    );
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));
    // The shell closed the window itself when it took the session.
    assert_eq!(harness.addons.take_sign_in_window(), None);

    // Disconnect deletes the kept session and the window's browsing data.
    ask(&mut harness, false);
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
}

#[test]
fn closing_the_window_cancels_and_a_refused_or_unanswered_session_fails_without_being_kept() {
    let sessions = FakeSessions::default();
    let mut harness = started("window-cancel", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));

    // Closed by hand: signed out, no problem shown, and nothing to close.
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    let out = harness
        .addons
        .sign_in_window_closed(ADDON, false, harness.now);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem, account.window),
        (AccountState::SignedOut, None, false)
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // A window that could not open says the sign-in failed.
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    let out = harness
        .addons
        .sign_in_window_closed(ADDON, true, harness.now);
    assert_eq!(
        account_for(&out, ADDON).unwrap().problem,
        Some("signInFailed")
    );

    // A session the add-on refuses fails the sign-in and is never kept.
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    harness
        .addons
        .sign_in_token(ADDON, AccountToken::new("stale-session"), harness.now);
    let out = harness.until(|out| {
        account_for(out, ADDON).is_some_and(|account| account.problem == Some("signInFailed"))
    });
    assert_eq!(
        account_for(&out, ADDON).unwrap().state,
        AccountState::SignedOut
    );
    assert_eq!(sessions.saved(), None);
    // So is a value that could never be a session, without asking the add-on.
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    let out = harness
        .addons
        .sign_in_token(ADDON, AccountToken::new("has space"), harness.now);
    assert_eq!(
        account_for(&out, ADDON).unwrap().problem,
        Some("signInFailed")
    );

    // Cancel in Settings and the time limit both close the window.
    sign_in(&mut harness, ADDON);
    assert!(matches!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(_))
    ));
    ask(&mut harness, false);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );
    settle(&mut harness);
    // The shell closed it.
    harness.addons.sign_in_window_cleared(harness.now);
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    let out = harness.addons.tick(harness.now + SIGN_IN_TIMEOUT);
    assert_eq!(
        account_for(&out, ADDON).unwrap().problem,
        Some("signInFailed")
    );
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );
    // No session was ever kept, and cancelling an open window leaves the store alone.
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 0));
}

#[test]
fn a_session_check_that_never_answers_fails_the_sign_in() {
    let sessions = FakeSessions::default();
    let mut harness = started("window-silent", ADDON, token_never_answered, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    harness
        .addons
        .sign_in_token(ADDON, AccountToken::new(GOOD), harness.now);
    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem),
        (AccountState::SignedOut, Some("signInFailed"))
    );
    assert_eq!(sessions.saved(), None);
    // The add-on is told to drop the session it may still be checking, and its answer leaves the problem shown.
    settle(&mut harness);
    assert_eq!(last_action(&harness).as_deref(), Some("signOut"));
    let out = harness.request(AddonRequest::Refresh);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem),
        (AccountState::SignedOut, Some("signInFailed"))
    );
    // The next sign-in starts from the window again.
    sign_in(&mut harness, ADDON);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(ADDON.into()))
    );
}

#[test]
fn only_the_official_soundcloud_add_on_gets_the_window() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("window-other", "other-web", window_flow, &sessions);
    harness.until(|out| {
        account_for(out, "other-web")
            .is_some_and(|account| account.state == AccountState::SignedOut)
    });
    // Its signInWindow answer is a sign-in that ended without an account, as before; no window, and the kept
    // SoundCloud session is never offered to it.
    let out = sign_in(&mut harness, "other-web");
    let account = account_for(&out, "other-web").unwrap();
    assert_eq!(
        (account.state, account.problem, account.window),
        (AccountState::SignedOut, Some("signInFailed"), false)
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // A session for it is ignored.
    assert!(
        harness
            .addons
            .sign_in_token("other-web", AccountToken::new(GOOD), harness.now)
            .is_empty()
    );
    assert_eq!(
        (sessions.saved().as_deref(), sessions.forgets()),
        (Some(GOOD), 0)
    );
}

#[test]
fn a_hand_copied_soundcloud_add_on_gets_no_window_and_no_session() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started_as(
        "window-copied",
        ADDON,
        SIGN_IN_WINDOW_MIN_ADDON,
        window_flow,
        &sessions,
        false,
    );
    // It runs, as any add-on the user turned on, but not as the signed release.
    harness.until(|out| {
        account_for(out, ADDON).is_some_and(|account| account.state == AccountState::SignedOut)
    });
    assert!(!harness.addons.is_verified(ADDON));
    // The kept session was not offered at start: still there, never deleted, and the account stays signed out.
    settle(&mut harness);
    assert_eq!(
        (sessions.saved().as_deref(), sessions.forgets()),
        (Some(GOOD), 0)
    );
    // Its signInWindow answer ends without an account, and no window opens.
    let out = sign_in(&mut harness, ADDON);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem, account.window),
        (AccountState::SignedOut, Some("signInFailed"), false)
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // A session from the shell for it is ignored and never reaches its standard input.
    assert!(
        harness
            .addons
            .sign_in_token(ADDON, AccountToken::new(GOOD), harness.now)
            .is_empty()
    );
    settle(&mut harness);
    assert_eq!(
        (sessions.saved().as_deref(), sessions.forgets()),
        (Some(GOOD), 0)
    );
}

#[test]
fn a_kept_session_is_offered_once_after_start_and_a_refused_one_is_deleted() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("window-restore", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedIn));
    assert_eq!(harness.addons.take_sign_in_window(), None);
    assert_eq!(sessions.forgets(), 0);

    let sessions = FakeSessions::holding("stale-session");
    let mut harness = started("window-restore-stale", ADDON, window_flow, &sessions);
    harness.until(|out| {
        account_for(out, ADDON).is_some_and(|account| account.state == AccountState::Checking)
    });
    let out = harness.until(has_account(AccountState::SignedOut));
    assert_eq!(account_for(&out, ADDON).unwrap().problem, None);
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
}

#[test]
fn uninstalling_the_soundcloud_add_on_deletes_its_kept_session() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("window-uninstall", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedIn));
    harness.uninstall(ADDON);
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
    assert!(!harness.folder(ADDON).exists());
}

#[test]
fn hello_offers_the_window_only_to_soundcloud_releases_that_read_it() {
    assert!(offers_sign_in_window(ADDON, "0.2.0"));
    assert!(offers_sign_in_window(ADDON, "1.0.0"));
    assert!(!offers_sign_in_window(ADDON, "0.1.2"));
    assert!(!offers_sign_in_window(ADDON, "not-a-version"));
    assert!(!offers_sign_in_window("other-web", "0.2.0"));

    let hello_of = |harness: &Harness| harness.spy.hellos.lock().unwrap()[0].clone();
    let sessions = FakeSessions::default();
    let mut harness = started("window-hello", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    assert_eq!(
        hello_of(&harness),
        json!({"type": "hello", "protocol": 1, "banana": env!("CARGO_PKG_VERSION"), "signInWindow": true})
    );

    // A SoundCloud release from before gets the hello it always did, and a window answer from it is a failed sign-in.
    let mut harness = started_at("window-hello-old", ADDON, "0.1.2", window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    assert_eq!(
        hello_of(&harness),
        json!({"type": "hello", "protocol": 1, "banana": env!("CARGO_PKG_VERSION")})
    );
    let out = sign_in(&mut harness, ADDON);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem, account.window),
        (AccountState::SignedOut, Some("signInFailed"), false)
    );
    assert_eq!(harness.addons.take_sign_in_window(), None);

    // Another add-on at the same version never hears of it.
    let harness = started("window-hello-other", "other-web", window_flow, &sessions);
    let hellos = || harness.spy.hellos.lock().unwrap().len();
    let give_up = Instant::now() + PATIENCE;
    while hellos() == 0 && Instant::now() < give_up {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        hello_of(&harness),
        json!({"type": "hello", "protocol": 1, "banana": env!("CARGO_PKG_VERSION")})
    );
}

#[test]
fn a_disconnect_that_cannot_delete_the_kept_session_leaves_the_account_signed_in() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("window-disconnect-stuck", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedIn));

    sessions.stuck(true);
    let out = ask(&mut harness, false);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem),
        (AccountState::SignedIn, Some("signOutFailed"))
    );
    // The add-on was not told to sign out, so Settings and the add-on still agree.
    settle(&mut harness);
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));

    // Once the delete works, Disconnect goes through.
    sessions.stuck(false);
    ask(&mut harness, false);
    let out = harness.until(has_account(AccountState::SignedOut));
    assert_eq!(account_for(&out, ADDON).unwrap().problem, None);
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
}

#[test]
fn an_uninstall_that_cannot_delete_the_kept_session_keeps_the_add_on() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("window-uninstall-stuck", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedIn));

    sessions.stuck(true);
    let out = harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    assert_eq!(
        state_of(&out, ADDON),
        Some((AddonState::On, Some("sessionNotRemoved")))
    );
    assert!(harness.folder(ADDON).exists());
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));

    sessions.stuck(false);
    harness.uninstall(ADDON);
    assert!(!harness.folder(ADDON).exists());
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
}

#[test]
fn uninstalling_with_the_window_open_waits_for_the_window_and_stops_if_its_data_stays() {
    let sessions = FakeSessions::default();
    let mut harness = started("window-uninstall-open", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    sign_in(&mut harness, ADDON);
    assert!(matches!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(_))
    ));

    // The window still uses its profile folder: its sign-in is cancelled and the shell closes it first. Nothing is
    // deleted or removed yet.
    let out = harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    assert_eq!(
        account_for(&out, ADDON).unwrap().state,
        AccountState::SignedOut
    );
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );
    assert_eq!(sessions.forgets(), 0);
    assert!(harness.folder(ADDON).exists());
    // Asked again while the Close is on its way to the shell: it still waits.
    harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    assert_eq!(harness.addons.take_sign_in_window(), None);
    assert_eq!(sessions.forgets(), 0);
    assert!(harness.folder(ADDON).exists());

    // The shell closed it, but its folder is still locked: the add-on stays, and says why.
    sessions.stuck(true);
    let out = harness.addons.sign_in_window_cleared(harness.now);
    assert_eq!(
        state_of(&out, ADDON),
        Some((AddonState::On, Some("sessionNotRemoved")))
    );
    assert!(harness.folder(ADDON).exists());
    // A second clear has nothing waiting.
    assert!(
        harness
            .addons
            .sign_in_window_cleared(harness.now)
            .is_empty()
    );

    // Trying again once the folder can go removes everything.
    sessions.stuck(false);
    harness.uninstall(ADDON);
    assert_eq!(sessions.forgets(), 1);
    assert!(!harness.folder(ADDON).exists());
}

#[test]
fn an_uninstall_after_cancel_waits_for_the_close_already_on_its_way() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started(
        "window-uninstall-after-cancel",
        ADDON,
        window_flow,
        &sessions,
    );
    harness.until(has_account(AccountState::SignedIn));
    ask(&mut harness, false);
    harness.until(has_account(AccountState::SignedOut));
    sessions.0.lock().unwrap().forgets = 0;
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    // Cancel in Settings: the Close goes out, and the shell has not answered yet.
    ask(&mut harness, false);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );

    harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    assert_eq!(sessions.forgets(), 0);
    assert!(harness.folder(ADDON).exists());

    harness.addons.sign_in_window_cleared(harness.now);
    assert_eq!(sessions.forgets(), 1);
    harness.settled();
    assert!(!harness.folder(ADDON).exists());
}

#[test]
fn a_new_sign_in_waits_for_the_close_on_its_way_and_an_uninstall_then_waits_once() {
    let sessions = FakeSessions::default();
    let mut harness = started("window-open-during-close", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    ask(&mut harness, false);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );
    settle(&mut harness);

    // A new sign-in while that Close is unanswered: no Open goes out yet.
    sign_in(&mut harness, ADDON);
    assert_eq!(harness.addons.take_sign_in_window(), None);
    // Once the shell says the old window is gone, the new one opens.
    harness.addons.sign_in_window_cleared(harness.now);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(ADDON.into()))
    );

    // The same again, with an Uninstall before the acknowledgement: no second Close is ever queued, and the one
    // acknowledgement finishes the uninstall.
    ask(&mut harness, false);
    assert_eq!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Close)
    );
    settle(&mut harness);
    sign_in(&mut harness, ADDON);
    harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    assert_eq!(harness.addons.take_sign_in_window(), None);
    assert_eq!(sessions.forgets(), 0);
    assert!(harness.folder(ADDON).exists());
    harness.addons.sign_in_window_cleared(harness.now);
    assert_eq!(harness.addons.take_sign_in_window(), None);
    assert_eq!(sessions.forgets(), 1);
    harness.settled();
    assert!(!harness.folder(ADDON).exists());
}

#[test]
fn a_window_that_closes_by_itself_during_an_uninstall_lets_it_finish() {
    let sessions = FakeSessions::default();
    let mut harness = started("window-uninstall-race", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedOut));
    sign_in(&mut harness, ADDON);
    harness.addons.take_sign_in_window();
    harness.request(AddonRequest::Uninstall { id: ADDON.into() });
    // The user closed the window before the shell saw the Close: that report finishes the uninstall.
    harness
        .addons
        .sign_in_window_closed(ADDON, false, harness.now);
    assert_eq!(sessions.forgets(), 1);
    harness.settled();
    assert!(!harness.folder(ADDON).exists());
}

#[test]
fn an_unanswered_restore_can_be_forgotten_from_the_signed_out_row() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("restore-forget", ADDON, token_never_answered, &sessions);
    harness.until(has_account(AccountState::Checking));
    // The status answer comes in and the kept session is sent; nothing answers it.
    settle(&mut harness);
    harness.now += REQUEST_TIMEOUT;
    let out = harness.addons.tick(harness.now);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(account.state, AccountState::SignedOut);
    assert_eq!(account.problem, Some(SESSION_RESTORE_FAILED));
    // The add-on is told to drop the session, but Banana still keeps it for the next start.
    settle(&mut harness);
    assert_eq!(last_action(&harness).as_deref(), Some("signOut"));
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));

    sessions.stuck(true);
    let out = ask(&mut harness, false);
    assert_eq!(
        account_for(&out, ADDON).unwrap().problem,
        Some(SIGN_OUT_FAILED)
    );
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));
    sessions.stuck(false);
    ask(&mut harness, false);
    assert_eq!(sessions.saved(), None);
}

#[test]
fn a_status_check_that_fails_before_the_restore_offers_to_forget_the_kept_session() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("restore-no-status", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::Checking));
    // The status question is still out: it times out before the session was ever offered.
    harness.now += REQUEST_TIMEOUT;
    let out = harness.addons.tick(harness.now);
    let account = account_for(&out, ADDON).unwrap();
    assert_eq!(account.state, AccountState::SignedOut);
    assert_eq!(account.problem, Some(SESSION_RESTORE_FAILED));
    ask(&mut harness, false);
    assert_eq!(sessions.saved(), None);
}

/// How often each add-on of these tests was handed a session.
fn count(tokens: &AtomicUsize, message: &Value) -> usize {
    if message["type"] == "accountToken" {
        tokens.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        0
    }
}

static OFFLINE_TOKENS: AtomicUsize = AtomicUsize::new(0);

/// The first two session checks find no internet.
fn offline_twice(message: &Value) -> Vec<Value> {
    if matches!(count(&OFFLINE_TOKENS, message), 1 | 2) {
        return vec![json!({"type": "error", "id": message["id"], "code": "offline"})];
    }
    window_flow(message)
}

static SILENT_TOKENS: AtomicUsize = AtomicUsize::new(0);

fn token_never_answered_and_counted(message: &Value) -> Vec<Value> {
    count(&SILENT_TOKENS, message);
    token_never_answered(message)
}

static REFUSED_TOKENS: AtomicUsize = AtomicUsize::new(0);

fn refused_and_counted(message: &Value) -> Vec<Value> {
    count(&REFUSED_TOKENS, message);
    window_flow(message)
}

/// Lets `pause` pass, and every answer the tick asked for arrive.
fn pass(harness: &mut Harness, pause: Duration) {
    harness.now += pause;
    harness.addons.tick(harness.now);
    settle(harness);
}

fn account_state(harness: &mut Harness) -> (AccountState, Option<&'static str>) {
    let out = harness.request(AddonRequest::Refresh);
    let account = account_for(&out, ADDON).unwrap();
    (account.state, account.problem)
}

#[test]
fn a_restore_that_found_no_internet_is_tried_again_and_signs_in_without_a_password() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("restore-offline", ADDON, offline_twice, &sessions);
    settle(&mut harness);
    assert_eq!(
        account_state(&mut harness),
        (AccountState::SignedOut, Some(SESSION_RESTORE_FAILED))
    );
    pass(&mut harness, RESTORE_PAUSES[0] - Duration::from_millis(1));
    assert_eq!(OFFLINE_TOKENS.load(Ordering::SeqCst), 1);
    pass(&mut harness, Duration::from_millis(1));
    assert_eq!(OFFLINE_TOKENS.load(Ordering::SeqCst), 2);
    pass(&mut harness, RESTORE_PAUSES[1]);
    assert_eq!(account_state(&mut harness), (AccountState::SignedIn, None));
    assert_eq!(harness.addons.take_sign_in_window(), None);
    assert_eq!(
        (sessions.saved().as_deref(), sessions.forgets()),
        (Some(GOOD), 0)
    );
}

#[test]
fn an_unanswered_restore_is_tried_a_few_times_and_then_left_for_the_next_run() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started(
        "restore-silent",
        ADDON,
        token_never_answered_and_counted,
        &sessions,
    );
    settle(&mut harness);
    for pause in RESTORE_PAUSES {
        pass(&mut harness, REQUEST_TIMEOUT);
        pass(&mut harness, pause);
    }
    pass(&mut harness, REQUEST_TIMEOUT);
    pass(&mut harness, Duration::from_secs(60 * 60));
    assert_eq!(
        SILENT_TOKENS.load(Ordering::SeqCst),
        1 + RESTORE_PAUSES.len()
    );
    assert_eq!(
        account_state(&mut harness),
        (AccountState::SignedOut, Some(SESSION_RESTORE_FAILED))
    );
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));
}

#[test]
fn a_refused_session_and_a_forgotten_one_are_not_tried_again() {
    let sessions = FakeSessions::holding("stale-session");
    let mut harness = started("restore-refused", ADDON, refused_and_counted, &sessions);
    settle(&mut harness);
    pass(&mut harness, RESTORE_PAUSES[0]);
    assert_eq!(REFUSED_TOKENS.load(Ordering::SeqCst), 1);
    assert_eq!(sessions.saved(), None);

    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("restore-dropped", ADDON, token_never_answered, &sessions);
    settle(&mut harness);
    pass(&mut harness, REQUEST_TIMEOUT);
    ask(&mut harness, false);
    settle(&mut harness);
    pass(&mut harness, RESTORE_PAUSES[0]);
    assert_eq!(last_action(&harness).as_deref(), Some("signOut"));
}

#[test]
fn a_session_windows_will_not_delete_is_not_tried_again_after_the_user_forgot_it() {
    for sign_in in [false, true] {
        let sessions = FakeSessions::holding(GOOD);
        let tag = format!("restore-stuck-{sign_in}");
        let mut harness = started(&tag, ADDON, token_never_answered, &sessions);
        settle(&mut harness);
        pass(&mut harness, REQUEST_TIMEOUT);
        sessions.stuck(true);
        ask(&mut harness, sign_in);
        assert_eq!(
            account_state(&mut harness),
            (AccountState::SignedOut, Some("signOutFailed"))
        );
        let asked = harness.spy.account_actions.lock().unwrap().len();
        pass(&mut harness, RESTORE_PAUSES[0]);
        assert_eq!(harness.spy.account_actions.lock().unwrap().len(), asked);
    }
}

#[test]
fn a_new_window_sign_in_forgets_the_prior_session_before_opening() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("restore-replace", ADDON, token_never_answered, &sessions);
    harness.until(has_account(AccountState::Checking));
    // The status answer comes in and the kept session is sent; nothing answers it.
    settle(&mut harness);
    harness.now += REQUEST_TIMEOUT;
    harness.addons.tick(harness.now);
    // The add-on answers the sign-out that follows an unanswered session.
    settle(&mut harness);

    sign_in(&mut harness, ADDON);
    assert_eq!(sessions.saved(), None);
    assert!(matches!(
        harness.addons.take_sign_in_window(),
        Some(SignInWindowCommand::Open(id)) if id == ADDON
    ));
}

#[test]
fn removing_the_add_on_folder_retries_failed_session_cleanup_on_refresh() {
    let sessions = FakeSessions::holding(GOOD);
    let mut harness = started("folder-removed", ADDON, window_flow, &sessions);
    harness.until(has_account(AccountState::SignedIn));
    std::fs::remove_dir_all(harness.folder(ADDON)).unwrap();

    sessions.stuck(true);
    harness.request(AddonRequest::Refresh);
    assert_eq!(sessions.saved().as_deref(), Some(GOOD));
    sessions.stuck(false);
    harness.request(AddonRequest::Refresh);
    assert_eq!((sessions.saved(), sessions.forgets()), (None, 1));
    harness.request(AddonRequest::Refresh);
    assert_eq!(sessions.forgets(), 1);
}
