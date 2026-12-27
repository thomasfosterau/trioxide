use super::*;

fn options() -> Options {
    Options {
        max_deflate_table_size: 4096,
        peer_max_concurrent_streams: 100,
        max_send_header_block_length: 65536,
        max_settings: 32,
        padding: Padding::None,
        reset_burst: 1000.0,
        reset_rate: 33.0,
        max_header_pairs: 128,
        max_reserved_streams: 200,
        allows_blanks: false,
    }
}

fn headers(list: &[(&str, &str)]) -> Vec<Header> {
    let header = |&(name, value): &(&str, &str)| Header {
        name: name.as_bytes().into(),
        value: value.as_bytes().into(),
        is_sensitive: false,
    };
    list.iter().map(header).collect()
}

fn get() -> Vec<Header> {
    headers(&[
        (":method", "GET"),
        (":scheme", "http"),
        (":path", "/"),
        (":authority", "example.org"),
    ])
}

/// Gives one side what the other one sends, in small parts, and returns what happened there.
fn pass(from: &mut Session, to: &mut Session) -> Vec<Event> {
    while from.send() {}
    let mut happened = Vec::new();
    for part in mem::take(&mut from.output).chunks(7) {
        let mut rest = part;
        while !rest.is_empty() {
            let amount = to.receive(rest).expect("valid");
            rest = &rest[amount..];
            happened.extend(to.events.drain(..));
        }
    }
    happened
}

fn pair(padding: Padding) -> (Session, Session) {
    let mut client = Session::new(false, options());
    let mut server = Session::new(
        true,
        Options {
            padding,
            ..options()
        },
    );
    client.send_settings(Vec::new());
    server.send_settings(vec![(setting::MAX_CONCURRENT_STREAMS, 1)]);
    pass(&mut client, &mut server);
    pass(&mut server, &mut client);
    pass(&mut client, &mut server);
    (client, server)
}

fn body(events: &[Event]) -> Vec<u8> {
    let mut body = Vec::new();
    for event in events {
        if let Event::Data { bytes, .. } = event {
            body.extend_from_slice(bytes);
        }
    }
    body
}

#[test]
fn answers_a_request_with_every_padding() {
    for padding in [Padding::None, Padding::Aligned, Padding::Most] {
        let (mut client, mut server) = pair(padding);
        let id = client.request(get(), After::End).expect("a stream");
        let happened = pass(&mut client, &mut server);
        assert!(matches!(
            &happened[..],
            [Event::Headers { id: 1, category: Category::Request, headers, .. }]
                if headers.len() == 4
        ));
        // It ends with trailers.
        let content: Vec<u8> = (0..40_000_u32)
            .map(|index| index.to_be_bytes()[3])
            .collect();
        server.send_headers(id, headers(&[(":status", "200")]), After::Body);
        server.write(id, content.clone(), Some(7));
        server.body(id).has_trailers = true;
        server.end_body(id);
        let happened = pass(&mut server, &mut client);
        assert_eq!(server.writes, [7]);
        assert!(matches!(
            server.events.front(),
            Some(Event::WantsTrailers(1))
        ));
        assert_eq!(body(&happened), content);
        server.send_headers(id, headers(&[("a", "b")]), After::End);
        let happened = pass(&mut server, &mut client);
        assert!(matches!(
            happened[..],
            [
                Event::Headers {
                    category: Category::Headers,
                    ..
                },
                Event::StreamClosed { id: 1, code: 0 },
            ]
        ));
        assert_eq!(server.streams.len() + client.streams.len(), 0);
    }
}

#[test]
fn waits_for_the_window() {
    let (mut client, mut server) = pair(Padding::None);
    let id = client.request(get(), After::End).expect("a stream");
    pass(&mut client, &mut server);
    server.send_headers(id, headers(&[(":status", "200")]), After::Body);
    server.write(id, vec![1; 100_000], None);
    server.end_body(id);
    let mut received = 0;
    let mut rounds = 0;
    while server.stream(id).is_some() {
        let amount = body(&pass(&mut server, &mut client)).len();
        assert!(amount <= 65535);
        received += amount;
        client.consume(id, amount);
        pass(&mut client, &mut server);
        rounds += 1;
    }
    assert_eq!((received, rounds), (100_000, 2));
}

#[test]
fn opens_no_more_streams_than_allowed() {
    let (mut client, mut server) = pair(Padding::None);
    client.request(get(), After::End).expect("a stream");
    client.request(get(), After::End).expect("a stream");
    assert_eq!(pass(&mut client, &mut server).len(), 1);
    assert!(!client.wants_write());
    server.send_headers(1, headers(&[(":status", "204")]), After::End);
    pass(&mut server, &mut client);
    server.events.clear();
    assert_eq!(pass(&mut client, &mut server).len(), 1);
}

#[test]
fn says_what_was_wrong() {
    let (mut client, mut server) = pair(Padding::None);
    // Data for a stream that isn't there
    client
        .output
        .extend([0, 0, 1, frame::DATA, 0, 0, 0, 0, 1, 0]);
    pass(&mut client, &mut server);
    assert!(server.send());
    assert!(server.output.ends_with(b"\0\0\0\x01DATA: stream in idle"));
    assert!(!server.wants_read() && !server.wants_write());
    let mut server = Session::new(true, options());
    assert_eq!(server.receive(b"GET / HTTP/1.1\r\n"), Err(Fault::BadMagic));
}

#[test]
fn counts_resets() {
    let (mut client, mut server) = pair(Padding::None);
    server.resets.tokens = 2.0;
    server.resets.rate = 0.0;
    for _ in 0..3 {
        assert!(!server.is_ending);
        let id = client.request(get(), After::End).expect("a stream");
        pass(&mut client, &mut server);
        client.reset(id, code::CANCEL);
        pass(&mut client, &mut server);
    }
    assert!(server.is_ending);
}

#[test]
fn keeps_settings_that_it_does_not_know() {
    let (mut client, mut server) = pair(Padding::None);
    client.send_settings(vec![(0x99, 7), (0x10, 1)]);
    pass(&mut client, &mut server);
    let custom: Vec<_> = server
        .remote
        .custom
        .iter()
        .map(|(&id, &value)| (id, value))
        .collect();
    assert_eq!(custom, [(0x10, 1), (0x99, 7)]);
}

#[test]
fn sends_no_empty_frame_before_trailers() {
    let (mut client, mut server) = pair(Padding::None);
    let id = client.request(get(), After::End).expect("a stream");
    pass(&mut client, &mut server);
    server.send_headers(id, headers(&[(":status", "200")]), After::Body);
    server.body(id).has_trailers = true;
    server.write(id, b"all".into(), None);
    pass(&mut server, &mut client);
    server.end_body(id);
    assert!(pass(&mut server, &mut client).is_empty());
    assert!(matches!(
        server.events.front(),
        Some(Event::WantsTrailers(1))
    ));
}
