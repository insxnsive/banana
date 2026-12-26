use super::*;

#[test]
fn a_sign_in_reads_the_storefront_as_account_evidence() {
    let mut rig = new_rig(&[]);
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    let us = StorefrontId::new("us").unwrap();
    assert!(
        events(&out).contains(&&AppleEvent::Account(AppleAccount::SignedIn(Some(
            AccountEvidence {
                storefront: us,
                library_fingerprint: None
            }
        )))),
        "an empty library has no fingerprint: {out:?}"
    );
    // The same sign-in reported again is not a new account.
    rig.send(auth(AuthState::SignedIn));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.sent(), ["/v1/me/storefront", "/v1/me/library/songs"]);
    // Evidence that cannot be read is unknown, never a guess.
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().storefront_status = Some(500);
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    assert!(events(&out).contains(&&AppleEvent::Account(AppleAccount::SignedIn(None))));
}

/// After an expired playback authorization, signing in again reads the account evidence again, so
/// the router can confirm the same account and resume the suspended queue.
#[test]
fn a_sign_in_after_an_expired_authorization_reads_the_evidence_again() {
    let mut rig = new_rig(&[]);
    rig.send(auth(AuthState::SignedIn));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    rig.send(load(Some(slot(1, "a1")), [None, None]));
    let out = rig.send(notice(Event::Error(HelperError {
        code: ErrorCode::PlaybackFailed,
        message: "AUTHORIZATION_ERROR: not authorized".into(),
    })));
    assert!(events(&out).contains(&&AppleEvent::Account(AppleAccount::Expired)));
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(_))))
    });
    assert!(!events(&out).is_empty());
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/me/library/songs",
            "/v1/me/storefront",
            "/v1/me/library/songs"
        ]
    );
}

#[test]
fn sign_in_and_sign_out_reach_the_helper() {
    let mut rig = new_rig(&[]);
    rig.send(WorkerMsg::Requests(vec![
        AppleRequest::SignIn,
        AppleRequest::SignOut,
    ]));
    assert_eq!(rig.port.take(), ["authorize", "signOut"]);
}

#[test]
fn the_core_thread_hears_who_is_signed_in_and_again_after_a_refused_sign_out() {
    use banana_apple::protocol::{AuthStatus, Received};
    let mut rig = new_rig(&[]);
    let mut out = Vec::new();
    let auth = |state, reply_to| {
        WorkerMsg::Notice(Notice::Event(Received {
            event: Event::AuthStatus(AuthStatus {
                configured: true,
                state,
                reason: None,
            }),
            reply_to,
        }))
    };
    rig.worker.handle(auth(AuthState::SignedIn, None), &mut out);
    rig.worker.handle(auth(AuthState::SignedIn, None), &mut out);
    rig.worker
        .handle(WorkerMsg::Requests(vec![AppleRequest::SignOut]), &mut out);
    // Apple's script refused.
    rig.worker
        .handle(auth(AuthState::SignedIn, Some(1)), &mut out);
    rig.worker
        .handle(auth(AuthState::SignedOut, None), &mut out);
    let told: Vec<bool> = out
        .iter()
        .filter_map(|o| match o {
            WorkerOut::SignedIn(signed_in) => Some(*signed_in),
            _ => None,
        })
        .collect();
    assert_eq!(told, [true, true, false]);
}

#[test]
fn the_core_thread_hears_when_a_sign_out_is_owed_and_when_it_is_done() {
    use banana_apple::protocol::{AuthStatus, Received};
    let mut rig = new_rig(&[]);
    let mut out = Vec::new();
    let owed = |out: &[WorkerOut]| -> Vec<bool> {
        out.iter()
            .filter_map(|o| match o {
                WorkerOut::SignOutOwed(owed) => Some(*owed),
                _ => None,
            })
            .collect()
    };
    rig.worker
        .handle(WorkerMsg::Requests(vec![AppleRequest::SignOut]), &mut out);
    assert_eq!(owed(&out), [true]);
    out.clear();
    // The port numbers its commands from one.
    rig.worker.handle(
        WorkerMsg::Notice(Notice::Event(Received {
            event: Event::AuthStatus(AuthStatus {
                configured: true,
                state: AuthState::SignedOut,
                reason: None,
            }),
            reply_to: Some(1),
        })),
        &mut out,
    );
    assert_eq!(owed(&out), [false]);
}

#[test]
fn an_artist_page_in_flight_at_sign_out_or_a_new_sign_in_is_never_reported() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]).showing();
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_artist = true;
            a.artist_songs = vec!["201".into()];
            a.artist_albums = vec!["301".into()];
            a.artist_art = Art::Own;
        }
        rig.send(artist_request(9, "5765"));
        wait_for_request(&mut rig, "/artists/");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Artist(9, ..))),
            "the page is waiting"
        );
        if new_sign_in {
            // Signed out and in again as someone else: the earlier account's page is not answered.
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        assert!(
            !rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Artist(..))),
            "new_sign_in {new_sign_in}"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(artist_traffic(&late), 0, "{late:?}");
    }
}

/// Everything a search says in some output: results, covers, failures and artists.
fn search_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                AppleEvent::SearchResults { .. }
                    | AppleEvent::SearchFailed { .. }
                    | AppleEvent::PageArt {
                        page: ArtPage::Search { .. },
                        ..
                    }
                    | AppleEvent::TrackArtists(_)
            )
        })
        .count()
}

#[test]
fn a_search_in_flight_at_sign_out_or_a_new_sign_in_is_never_reported_and_a_fresh_one_works() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]).showing();
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_search = true;
            a.search_art = Art::Own;
        }
        rig.send(search(7));
        wait_for_request(&mut rig, "/search");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Search(7, _))),
            "the search is waiting"
        );
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        assert!(
            !rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Search(..))),
            "new_sign_in {new_sign_in}"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(search_traffic(&late), 0, "{late:?}");
        assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0, "no cover");
        // After the reconnect a new search works as usual, with its artists and covers.
        rig.link.0.lock().unwrap().hold_search = false;
        rig.send(search(8));
        let out = rig.until(|seen| !pairs(seen).is_empty() && !covers(seen).is_empty());
        assert!(
            events(&out)
                .iter()
                .any(|e| matches!(e, AppleEvent::SearchResults { query_id: 8, .. })),
            "{out:?}"
        );
        assert!(
            events(&out)
                .iter()
                .all(|e| !matches!(e, AppleEvent::SearchResults { query_id: 7, .. }))
        );
    }
}

/// What a playback lookup tells the router: track metadata and artist links.
fn lookup_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Tracks(_) | AppleEvent::TrackArtists(_)))
        .count()
}

#[test]
fn a_playback_lookup_in_flight_at_sign_out_or_a_new_sign_in_tells_the_router_nothing() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&["a2"]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_lookup = true;
            a.lookup_artists = true;
        }
        rig.send(load(
            Some(slot(1, "a1")),
            [Some(slot(2, "a2")), Some(slot(3, "a3"))],
        ));
        wait_for_request(&mut rig, "/songs");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Lookup(..))),
            "the lookup is waiting"
        );
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            lookup_traffic(&late),
            0,
            "no track and no artist link of the old account: {late:?}"
        );
        assert!(
            !events(&late)
                .iter()
                .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. }))),
            "the old answer confirms nothing"
        );
        // The same account asks again for a fresh playback window: its lookup works as usual.
        rig.link.0.lock().unwrap().hold_lookup = false;
        rig.send(load(
            Some(slot(11, "a1")),
            [Some(slot(12, "a2")), Some(slot(13, "a3"))],
        ));
        let out = rig.until(|seen| {
            lookup_traffic(seen) == 2
                && events(seen)
                    .iter()
                    .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
        });
        assert!(
            events(&out)
                .iter()
                .any(|e| matches!(e, AppleEvent::Tracks(tracks) if tracks.len() == 1)),
            "{out:?}"
        );
        assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    }
}

#[test]
fn an_old_playback_answer_is_dropped_and_the_engine_asks_again_for_what_it_still_waits_for() {
    let mut rig = new_rig(&["a2"]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.hold_lookup = true;
        a.lookup_artists = true;
    }
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/songs");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    release(&rig);
    let late = rig.drain(Duration::from_millis(200));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    // The same window is still the engine's: after its back-off it asks again, and the new answer is taken.
    rig.link.0.lock().unwrap().hold_lookup = false;
    let out = rig.until(|seen| lookup_traffic(seen) == 2);
    assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    assert!(
        events(&out)
            .iter()
            .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
    );
}

#[test]
fn a_playback_lookup_that_still_waits_for_its_storefront_at_sign_out_is_not_read() {
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().lookup_artists = true;
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Lookup(..))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    assert!(
        rig.sent().iter().all(|p| !p.ends_with("/songs")),
        "{:?}",
        rig.sent()
    );
}

#[test]
fn a_sign_out_the_helper_reports_retires_the_playback_lookups_in_flight() {
    // The second round starts after an expired authorization, when the worker already took the account for signed out.
    for already_taken_for_signed_out in [false, true] {
        let mut rig = signed_in_rig(&["a2"]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_lookup = true;
            a.lookup_artists = true;
        }
        rig.send(load(
            Some(slot(1, "a1")),
            [Some(slot(2, "a2")), Some(slot(3, "a3"))],
        ));
        wait_for_request(&mut rig, "/songs");
        let before = rig.worker.account_gen;
        if already_taken_for_signed_out {
            rig.worker.signed_in = false;
        }
        rig.send(auth(AuthState::SignedOut));
        assert_ne!(rig.worker.account_gen, before, "the account ended");
        assert!(
            rig.worker.storefront.is_none(),
            "the signed out account's storefront is forgotten"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            lookup_traffic(&late),
            0,
            "no track and no artist link of the signed out account: {late:?}"
        );
        assert!(
            !events(&late)
                .iter()
                .any(|e| matches!(e, AppleEvent::Report(_))),
            "and no confirmation: {late:?}"
        );
        // The same account signs in again: a new lookup works as usual.
        rig.link.0.lock().unwrap().hold_lookup = false;
        rig.send(auth(AuthState::SignedIn));
        rig.send(load(
            Some(slot(11, "a1")),
            [Some(slot(12, "a2")), Some(slot(13, "a3"))],
        ));
        let out = rig.until(|seen| {
            lookup_traffic(seen) == 2
                && events(seen)
                    .iter()
                    .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
        });
        assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    }
}

#[test]
fn the_page_s_sign_out_forgets_the_storefront_of_the_account() {
    let mut rig = signed_in_rig(&[]);
    assert!(rig.worker.storefront.is_some(), "read for the evidence");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.storefront.is_none());
}

/// A restarted helper signs the account in again before the owed sign-out reaches it.
#[test]
fn an_account_with_an_owed_sign_out_is_not_used_until_the_helper_answers() {
    let account = |out: &[WorkerOut]| {
        (events(out).iter()).any(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(_))))
    };
    let mut rig = new_rig(&[]);
    rig.send(auth(AuthState::SignedIn));
    rig.until(account);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
    rig.send(WorkerMsg::Notice(Notice::Status(Status::Ready)));
    assert_eq!(rig.port.take(), ["signOut", "signOut"]);
    let before = rig.sent();
    let mut out = rig.send(auth(AuthState::SignedIn));
    out.extend(rig.drain(Duration::from_millis(100)));
    assert!(!account(&out), "{out:?}");
    assert_eq!(rig.sent(), before, "no storefront read");
    // Its refusal names the sign-out: the account is in use again.
    rig.send(WorkerMsg::Notice(Notice::Event(Received {
        event: Event::AuthStatus(AuthStatus {
            configured: true,
            state: AuthState::SignedIn,
            reason: None,
        }),
        reply_to: Some(1),
    })));
    rig.until(account);
    assert!(rig.sent().len() > before.len());
}

#[test]
fn a_storefront_read_that_an_account_change_outdated_is_not_kept_and_the_engine_asks_again() {
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/v1/me/storefront");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    release(&rig);
    let late = rig.drain(Duration::from_millis(300));
    assert!(
        rig.worker.storefront.is_none(),
        "the old read must not fill the cache"
    );
    assert!(rig.sent().iter().all(|p| !p.ends_with("/songs")));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    // The engine still waits for its items: after its back-off it asks again, reads the storefront for itself, and is answered.
    rig.link.0.lock().unwrap().hold_storefront = false;
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
    });
    assert!(lookup_traffic(&out) >= 1, "{out:?}");
    assert!(rig.worker.storefront.is_some());
    // The same for a sign-out that the helper reports.
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(auth(AuthState::SignedIn));
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/v1/me/storefront");
    rig.send(auth(AuthState::SignedOut));
    release(&rig);
    rig.drain(Duration::from_millis(300));
    assert!(rig.worker.storefront.is_none());
}

#[test]
fn the_evidence_of_a_sign_in_that_a_sign_out_outdated_is_never_reported() {
    // The storefront read is still waiting, then the library read.
    for hold_library in [false, true] {
        let mut rig = new_rig(&[]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_storefront = !hold_library;
            a.hold_library = hold_library;
        }
        rig.send(auth(AuthState::SignedIn));
        wait_for_request(
            &mut rig,
            if hold_library {
                "/v1/me/library/songs"
            } else {
                "/v1/me/storefront"
            },
        );
        rig.send(auth(AuthState::SignedOut));
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            evidence_events(&late),
            0,
            "hold_library {hold_library}: {late:?}"
        );
        assert!(rig.worker.storefront.is_none() || hold_library);
        // The next sign-in reads its own evidence.
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_storefront = false;
            a.hold_library = false;
        }
        rig.send(auth(AuthState::SignedIn));
        let out = rig.until(|seen| evidence_events(seen) == 1);
        assert_eq!(evidence_events(&out), 1);
    }
}

#[test]
fn a_search_that_still_waits_for_its_storefront_at_sign_out_is_dropped() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Search(7, _))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(search_traffic(&late), 0, "{late:?}");
    assert!(rig.sent().iter().all(|p| !p.ends_with("/search")));
}

#[test]
fn an_artist_read_that_still_waits_for_its_storefront_at_sign_out_is_dropped() {
    let mut rig = new_rig(&[]);
    rig.send(artist_request(9, "5765"));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Artist(9, ..))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(artist_traffic(&late), 0, "{late:?}");
    assert!(rig.sent().iter().all(|p| !p.contains("/artists/")));
}

#[test]
fn the_artists_of_results_in_flight_at_sign_out_are_never_reported() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().hold_refs = true;
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { .. }))
    });
    wait_for_request(&mut rig, "/songs");
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Artists(..)))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(
        !rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Artists(..)))
    );
    release(&rig);
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(artist_traffic(&late), 0, "{late:?}");
}

fn evidence_after_sign_in(
    library: &[&'static str],
    library_status: Option<u16>,
) -> AccountEvidence {
    let mut rig = new_rig(&[]);
    {
        let mut answers = rig.link.0.lock().unwrap();
        answers.library = library.to_vec();
        answers.library_status = library_status;
    }
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    let found = events(&out).into_iter().find_map(|e| match e {
        AppleEvent::Account(AppleAccount::SignedIn(Some(evidence))) => Some(evidence.clone()),
        _ => None,
    });
    found.expect("evidence")
}

/// A sign-in reads the library, so a sign-in to the same account is recognised and another is not.
#[test]
fn a_sign_in_fingerprints_the_library_so_the_same_account_is_recognised() {
    use banana_core::account::AccountMatch;
    let first = evidence_after_sign_in(&["i.a1", "i.b2"], None);
    assert!(first.library_fingerprint.is_some(), "{first:?}");
    let again = evidence_after_sign_in(&["i.a1", "i.b2"], None);
    assert_eq!(first.compare(&again), AccountMatch::Confirmed);
    let other = evidence_after_sign_in(&["i.zz"], None);
    assert_eq!(first.compare(&other), AccountMatch::Different);
    // A library that cannot be read is unknown: the router fails closed on it.
    let unread = evidence_after_sign_in(&["i.a1", "i.b2"], Some(500));
    assert_eq!(unread.library_fingerprint, None);
    assert_eq!(first.compare(&unread), AccountMatch::Unknown);
}

#[test]
fn a_search_started_before_sign_out_cannot_repopulate_the_allowlist_afterwards() {
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_search = true;
    rig.send(WorkerMsg::Requests(vec![AppleRequest::Search {
        query_id: 200,
        query: "song".into(),
    }]));
    rig.drain(Duration::from_millis(40));
    assert!(
        rig.sent().iter().any(|path| path.ends_with("/search")),
        "the search was sent"
    );
    // Signing out raises the account generation and drops the waiting search before its answer arrives.
    let out = rig.send(auth(AuthState::SignedOut));
    assert!(
        states(&out).contains(&(generation + 1, AppleBrowseEnabled::NONE)),
        "{out:?}"
    );
    assert!(
        !rig.worker
            .waiting
            .iter()
            .any(|waiting| matches!(waiting, Waiting::Search(..))),
        "the old account's search is dropped"
    );
    rig.release_search();
    let late = rig.drain(Duration::from_millis(120));
    assert!(
        !events(&late).iter().any(|event| matches!(
            event,
            AppleEvent::SearchResults { .. }
                | AppleEvent::SearchFailed { .. }
                | AppleEvent::PageArt { .. }
                | AppleEvent::TrackArtists(_)
        )),
        "a stale search must not reach the host allowlist or name artists afterwards: {late:?}"
    );
}

fn evidence_after(out: &[WorkerOut]) -> bool {
    events(out).iter().any(|event| match event {
        AppleEvent::Account(AppleAccount::SignedIn(_)) => true,
        AppleEvent::BrowseState { enabled, .. } => enabled.library_songs,
        _ => false,
    })
}

#[test]
fn late_sign_in_evidence_after_sign_out_or_helper_replacement_never_enables_browsing() {
    // 1. Helper sign-out while the storefront read of the sign-in is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(auth(AuthState::SignedIn));
    wait_for_request(&mut rig, "/v1/me/storefront");
    let out = rig.send(auth(AuthState::SignedOut));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late storefront evidence must not sign in: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);
    assert!(
        rig.worker.storefront.is_none(),
        "stale storefront not cached"
    );
    let refused = rig.browse(500, req(AppleBrowseView::LibrarySongs));
    assert_eq!(
        failure_for(&refused, 500)
            .expect("signed-out browse refused")
            .4,
        AppleBrowseFailure::NotConnected
    );

    // 2. Helper sign-out while the library fingerprint read of the sign-in is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    wait_for_request(&mut rig, "/v1/me/library/songs");
    let out = rig.send(auth(AuthState::SignedOut));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late library evidence must not sign in: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);

    // 3. The page's Sign out while the library fingerprint read is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    wait_for_request(&mut rig, "/v1/me/library/songs");
    let out = rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late evidence after page Sign out: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);

    // 4. Helper replacement (Recovering) while the library fingerprint read is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    wait_for_request(&mut rig, "/v1/me/library/songs");
    rig.send(WorkerMsg::Notice(Notice::Status(
        banana_apple::machine::Status::Recovering,
    )));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    assert!(
        !evidence_after(&late),
        "late evidence after helper replacement: {late:?}"
    );
    assert!(
        !states(&late)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);
    assert!(rig.worker.storefront.is_none());
}

/// The router clears the whole queue, local songs too, when it cannot tell that the account is the same. One read that
/// fails in passing, as right after a helper restart, must not come to that.
#[test]
fn an_evidence_read_that_fails_in_passing_is_asked_again() {
    for library in [false, true] {
        let mut rig = new_rig(&[]);
        // The tries are counted from the sign-in, not from the start of Banana.
        rig.worker.clock -= Duration::from_secs(600);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.library = vec!["i.one"];
            if library {
                a.library_status = Some(500);
            } else {
                a.storefront_limited = 1;
            }
        }
        rig.send(auth(AuthState::SignedIn));
        wait_for_request(
            &mut rig,
            if library {
                "/library/songs"
            } else {
                "/storefront"
            },
        );
        rig.link.0.lock().unwrap().library_status = None;
        let out = rig.until(|seen| evidence_events(seen) > 0);
        assert!(
            events(&out).iter().any(|e| matches!(
                e,
                AppleEvent::Account(AppleAccount::SignedIn(Some(AccountEvidence {
                    library_fingerprint: Some(_),
                    ..
                })))
            )),
            "library {library}: {out:?}"
        );
    }
}

/// The same for a read that Apple refuses in passing: no wipe, no sign-out.
#[test]
fn an_evidence_read_that_is_refused_in_passing_is_asked_again() {
    for (library, status) in [(false, 401), (false, 403), (true, 401), (true, 403)] {
        let mut rig = new_rig(&[]);
        rig.link.0.lock().unwrap().library = vec!["i.one"];
        let refuse = |rig: &Rig, status| {
            let mut a = rig.link.0.lock().unwrap();
            if library {
                a.library_status = status;
            } else {
                a.storefront_status = status;
            }
        };
        refuse(&rig, Some(status));
        let mut out = rig.send(auth(AuthState::SignedIn));
        wait_for_request(
            &mut rig,
            if library {
                "/library/songs"
            } else {
                "/storefront"
            },
        );
        refuse(&rig, None);
        out.extend(rig.until(|seen| evidence_events(seen) > 0));
        let accounts: Vec<_> = events(&out)
            .into_iter()
            .filter_map(|e| match e {
                AppleEvent::Account(account) => Some(account),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                accounts[..],
                [AppleAccount::SignedIn(Some(AccountEvidence {
                    library_fingerprint: Some(_),
                    ..
                }))]
            ),
            "library {library}, {status}: {accounts:?}"
        );
    }
}

/// Apple goes on refusing the sign-in, as when it expired. The songs are set aside and not removed, the card offers Sign in,
/// nothing is remembered as a sign-out, and the next sign-in is compared again.
#[test]
fn a_sign_in_apple_keeps_refusing_sets_the_account_aside() {
    for status in [401, 403] {
        let mut rig = new_rig(&[]);
        rig.send(WorkerMsg::Notice(Notice::Status(Status::Ready)));
        rig.link.0.lock().unwrap().storefront_status = Some(status);
        let mut out = rig.send(auth(AuthState::SignedIn));
        out.extend(rig.until(|seen| {
            events(seen)
                .iter()
                .any(|e| matches!(e, AppleEvent::Account(_)))
        }));
        out.extend(rig.drain(Duration::from_millis(40)));
        assert_eq!(
            evidence_events(&out),
            0,
            "never an unknown account: {out:?}"
        );
        let accounts = events(&out)
            .into_iter()
            .filter(|e| matches!(e, AppleEvent::Account(_)))
            .count();
        assert_eq!(accounts, 1);
        assert!(events(&out).contains(&&AppleEvent::Account(AppleAccount::Expired)));
        assert!(events(&out).contains(&&AppleEvent::Status {
            state: banana_ipc::AppleState::SignedOut,
            reason: None
        }));
        assert!(
            !out.iter().any(|o| matches!(o, WorkerOut::SignedIn(false))),
            "the next start opens the player as before"
        );
        assert_eq!(rig.sent().len(), 1 + usize::from(EVIDENCE_RETRIES));
        assert!(!rig.worker.browse.connected);

        rig.link.0.lock().unwrap().storefront_status = None;
        rig.send(auth(AuthState::SignedIn));
        let out = rig.until(|seen| evidence_events(seen) > 0);
        assert!(
            events(&out)
                .iter()
                .any(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(Some(_)))))
        );
    }
}

/// The sign-in expires while Banana is open: a refused library read leads to a check of the sign-in. A refusal that
/// lasts offers Sign in; a read refused on its own changes nothing.
#[test]
fn a_refused_library_read_checks_the_sign_in_again() {
    for (expired, status) in [(true, 401), (true, 403), (false, 403)] {
        let mut rig = signed_in_rig(&[]);
        rig.link.0.lock().unwrap().storefront_status = expired.then_some(status);
        rig.script_browse([BrowseReply::Status(status), BrowseReply::Status(status)]);
        let mut out = rig.browse(7, req(AppleBrowseView::LibrarySongs));
        let end = Instant::now() + PATIENCE;
        while rig.worker.recheck.is_some() {
            assert!(Instant::now() < end, "the check never ended");
            out.extend(rig.drain(Duration::from_millis(20)));
        }
        out.extend(rig.drain(Duration::from_millis(40)));
        assert_eq!(evidence_events(&out), 0, "no account is compared: {out:?}");
        assert_eq!(
            events(&out).contains(&&AppleEvent::Account(AppleAccount::Expired)),
            expired,
            "{status}: {out:?}"
        );
    }
}

/// Reads sent to a helper that is gone are never answered. They must not hold the slots the next sign-in check needs.
#[test]
fn reads_of_a_lost_helper_free_their_slots_at_once() {
    let mut rig = signed_in_rig(&[]);
    rig.link.0.lock().unwrap().hold_search = true;
    for id in 0..MAX_IN_FLIGHT as u32 {
        rig.send(search(id));
    }
    assert_eq!(rig.worker.catalog.in_flight(), MAX_IN_FLIGHT);
    rig.link
        .0
        .lock()
        .unwrap()
        .inbox
        .push_back(Notice::Status(Status::Recovering));
    let end = Instant::now() + PATIENCE;
    while rig.worker.catalog.in_flight() > 0 {
        assert!(Instant::now() < end, "the slots are still taken");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// An account nobody could check keeps the old queue only for a short while, however slowly the reads fail.
#[test]
fn the_evidence_is_not_asked_for_again_long_after_the_sign_in() {
    let mut rig = new_rig(&[]);
    rig.worker.evidence_since = rig.worker.now();
    assert!(!rig.worker.ask_evidence_again(&CatalogError::Decode));
    assert!(rig.worker.ask_evidence_again(&CatalogError::Timeout));
    rig.worker.clock = Instant::now()
        .checked_sub(EVIDENCE_WINDOW + Duration::from_secs(1))
        .expect("the computer has been on for a while");
    rig.worker.evidence_since = Duration::ZERO;
    assert!(!rig.worker.ask_evidence_again(&CatalogError::Timeout));
}
