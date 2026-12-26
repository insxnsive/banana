use super::*;
use std::sync::mpsc::RecvTimeoutError;

/// How long a test waits for something that must arrive. It only keeps a broken test from hanging forever, so it is
/// far longer than a slow computer needs. A test that proves speed has its own limit.
const WAIT: Duration = Duration::from_secs(60);

fn free_udp_port() -> u16 {
    UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
        .and_then(|socket| socket.local_addr())
        .map(|address| address.port())
        .expect("a free port")
}

fn events<M: Send + 'static>() -> (
    impl Fn(Event<M>) + Send + Sync + 'static,
    Receiver<Event<M>>,
) {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    (
        move |event| {
            let _ = tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send(event);
        },
        rx,
    )
}

fn next<M: std::fmt::Debug>(rx: &Receiver<Event<M>>) -> Event<M> {
    match rx.recv_timeout(WAIT) {
        Ok(event) => event,
        Err(RecvTimeoutError::Timeout) => panic!("no event within {WAIT:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("the sink is gone"),
    }
}

fn guest_of(port: u16, code: &str) -> (Guest, Receiver<Event<ToGuest>>) {
    let (sink, rx) = events();
    let guest = join_on(
        Code::parse(code).expect("a code"),
        vec![SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)],
        sink,
    )
    .expect("joining starts");
    (guest, rx)
}

#[test]
fn a_guest_with_the_code_joins_and_both_sides_talk() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    let (guest, guest_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&host_rx), Event::Joined));
    assert!(matches!(next(&guest_rx), Event::Joined));

    assert!(host.link.send(&ToGuest::State {
        n: 1,
        playing: true,
        pos: 500,
        at: 7
    }));
    match next(&guest_rx) {
        Event::Message(ToGuest::State { pos, .. }) => assert_eq!(pos, 500),
        other => panic!("{other:?}"),
    }
    assert!(guest.link.send(&ToHost::Ping { id: 4 }));
    assert!(matches!(
        next(&host_rx),
        Event::Message(ToHost::Ping { id: 4 })
    ));

    // Once the guest is in, the discovery port and the TCP port are closed.
    thread::sleep(Duration::from_millis(300));
    assert!(UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).is_ok());
    let (second, second_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&second_rx), Event::Ended(End::NotFound)));
    drop(second);

    guest.link.close(Some(&ToHost::Bye));
    assert!(matches!(next(&host_rx), Event::Ended(End::Left)));
    assert!(matches!(next(&guest_rx), Event::Ended(End::Closed)));
}

#[test]
fn wrong_codes_are_counted_and_end_the_session_at_the_limit() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    let wrong = if host.code == "ZZZ-ZZZ" {
        "YYY-YYY"
    } else {
        "ZZZ-ZZZ"
    };
    for left in (1..MAX_WRONG_TRIES).rev() {
        let (_guest, guest_rx) = guest_of(port, wrong);
        assert!(matches!(next(&guest_rx), Event::Ended(End::WrongCode)));
        match next(&host_rx) {
            Event::WrongTry { left: now } => assert_eq!(now, left),
            other => panic!("{other:?}"),
        }
    }
    let (_guest, guest_rx) = guest_of(port, wrong);
    assert!(matches!(next(&guest_rx), Event::Ended(End::WrongCode)));
    assert!(matches!(next(&host_rx), Event::Ended(End::TooManyTries)));
    // Not even the right code gets in now.
    thread::sleep(Duration::from_millis(300));
    let (_guest, guest_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&guest_rx), Event::Ended(End::NotFound)));
}

#[test]
fn a_guest_that_goes_away_without_a_word_ends_the_host_session() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    let (guest, guest_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&host_rx), Event::Joined));
    assert!(matches!(next(&guest_rx), Event::Joined));
    drop(guest);
    assert!(matches!(next(&host_rx), Event::Ended(End::Lost)));
}

#[test]
fn closing_a_waiting_session_closes_its_ports() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    // Two sessions on one PC cannot both wait.
    let (other, _) = events::<ToHost>();
    assert_eq!(
        host_on(port, Ipv4Addr::LOCALHOST, other).unwrap_err(),
        End::PortBusy
    );
    host.link.close(None);
    assert!(matches!(next(&host_rx), Event::Ended(End::Closed)));
    thread::sleep(Duration::from_millis(300));
    assert!(UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).is_ok());
}

#[test]
fn nobody_answering_ends_the_join() {
    let (_guest, guest_rx) = guest_of(free_udp_port(), "ABC-DEF");
    assert!(matches!(next(&guest_rx), Event::Ended(End::NotFound)));
}

#[test]
fn garbage_on_the_tcp_port_is_not_a_guess() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    // Find the TCP port the way a guest does, then send it noise.
    let hosts = discover(&[SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)]).expect("discovery");
    let mut noise = TcpStream::connect(hosts[0]).expect("connects");
    noise.write_all(&[0xff, 0xff, 1, 2, 3]).expect("writes");
    drop(noise);
    let (_guest, guest_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&host_rx), Event::Joined));
    assert!(matches!(next(&guest_rx), Event::Joined));
}

#[test]
fn a_sender_that_drips_bytes_does_not_hold_the_pairing() {
    let port = free_udp_port();
    let (sink, host_rx) = events();
    let host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    let hosts = discover(&[SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)]).expect("discovery");
    let mut drip = TcpStream::connect(hosts[0]).expect("connects");
    let started = Instant::now();
    // The length of a real pairing message, then one byte every 90 ms: the host gives up at its deadline.
    let _ = drip.write_all(&(PAIRING_LEN as u16).to_be_bytes());
    while drip.write_all(&[1]).is_ok() && started.elapsed() < PAIRING_DEADLINE * 3 {
        thread::sleep(Duration::from_millis(90));
    }
    let held = started.elapsed();
    assert!(
        held < PAIRING_DEADLINE + Duration::from_secs(2),
        "held for {held:?}"
    );
    let (_guest, guest_rx) = guest_of(port, &host.code);
    assert!(matches!(next(&host_rx), Event::Joined));
    assert!(matches!(next(&guest_rx), Event::Joined));
}

#[test]
fn a_pairing_frame_of_the_wrong_size_is_refused_at_once() {
    let port = free_udp_port();
    let (sink, _host_rx) = events();
    let _host = host_on(port, Ipv4Addr::LOCALHOST, sink).expect("a session");
    let hosts = discover(&[SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)]).expect("discovery");
    let mut wrong = TcpStream::connect(hosts[0]).expect("connects");
    wrong.write_all(&[0, 200]).expect("writes");
    wrong
        .set_read_timeout(Some(Duration::from_secs(4)))
        .expect("timeout");
    let started = Instant::now();
    let mut byte = [0u8; 1];
    // The host closes the connection instead of waiting for 200 bytes.
    assert!(matches!(wrong.read(&mut byte), Ok(0) | Err(_)));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_flood_of_discovery_answers_gives_a_few_hosts_one_per_address() {
    let fake = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).expect("a socket");
    let port = fake.local_addr().expect("address").port();
    let answering = thread::spawn(move || {
        let mut query = [0u8; 64];
        if let Ok((len, from)) = fake.recv_from(&mut query) {
            for tcp in 1..200u16 {
                let mut answer = ANSWER.to_vec();
                answer.extend_from_slice(&query[QUERY.len()..len]);
                answer.extend_from_slice(&tcp.to_be_bytes());
                let _ = fake.send_to(&answer, from);
            }
        }
    });
    let hosts = discover(&[SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)]).expect("discovery");
    answering.join().expect("the fake ends");
    assert_eq!(hosts.len(), 1);
}
