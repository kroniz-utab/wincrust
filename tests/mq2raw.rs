//! WIN seconds published by `raw2mq` to an MQTT broker reach `seedcrust` like those sent over UDP.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use common::*;
use win2sl_codec::TzOffset;

/// Read one MQTT packet as (type and flags, body).
fn read_packet(tcp: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut byte = [0u8];
    tcp.read_exact(&mut byte).unwrap();
    let kind = byte[0];
    let (mut len, mut shift) = (0usize, 0);
    loop {
        tcp.read_exact(&mut byte).unwrap();
        len |= usize::from(byte[0] & 0x7F) << shift;
        shift += 7;
        if byte[0] & 0x80 == 0 {
            break;
        }
    }
    let mut body = vec![0; len];
    tcp.read_exact(&mut body).unwrap();
    (kind, body)
}

fn publish(tcp: &mut TcpStream, topic: &str, payload: &[u8]) {
    let mut len = 2 + topic.len() + payload.len();
    let mut packet = vec![0x30];
    while len > 0x7F {
        packet.push((len & 0x7F) as u8 | 0x80);
        len >>= 7;
    }
    packet.push(len as u8);
    packet.extend((topic.len() as u16).to_be_bytes());
    packet.extend(topic.as_bytes());
    packet.extend(payload);
    tcp.write_all(&packet).unwrap();
}

/// Accept wincrust's next connection and its subscription to `topic`.
fn accept_subscriber(broker: &TcpListener, topic: &str) -> TcpStream {
    // Port scanners on a developer machine may connect first; only MQTT starts with 0x10.
    let mut tcp = loop {
        let (tcp, _) = broker.accept().unwrap();
        let mut first = [0u8];
        if tcp.peek(&mut first).is_ok_and(|n| n == 1) && first == [0x10] {
            break tcp;
        }
    };
    assert_eq!(read_packet(&mut tcp).0, 0x10, "expected CONNECT");
    tcp.write_all(&[0x20, 2, 0, 0]).unwrap();
    let (kind, body) = read_packet(&mut tcp);
    assert_eq!(kind, 0x82, "expected SUBSCRIBE");
    assert_eq!(&body[4..body.len() - 1], topic.as_bytes());
    tcp.write_all(&[0x90, 3, body[0], body[1], 0]).unwrap();
    tcp
}

#[test]
fn seconds_from_a_broker_reach_seedcrust_across_a_reconnect() {
    let mut crust = installed();
    let broker = TcpListener::bind("127.0.0.1:0").unwrap();
    let sl_port = free_tcp();
    crust.write(
        "etc/plugins/seedcrust.toml",
        &format!(
            "[server]\nbind_addr = '127.0.0.1'\nport = {sl_port}\n\
             [[drivers.mseedfifo]]\nname = 'wincrust'\nfifo_path = '{}'\n",
            crust.root().join("var/run/wincrust.fifo").display()
        ),
    );
    crust.write("etc/wincrust/a.map", "0A01 IA.AAA.00 BHZ\n");
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!(
            "[[receivers]]\nname = 'a'\nmaps = ['etc/wincrust/a.map']\n\
             [receivers.mq2raw]\nhost = '127.0.0.1'\nport = {}\n",
            broker.local_addr().unwrap().port()
        ),
    );
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();

    let start = now_secs() - 60;
    let send = |tcp: &mut TcpStream, seconds: std::ops::Range<i64>| {
        for s in seconds {
            publish(tcp, "win/data", &second_block(1, s, TzOffset::UTC));
        }
    };
    let mut tcp = accept_subscriber(&broker, "win/data");
    crust.wait_log("receiver 'a': subscribed to mqtt://127.0.0.1");
    // What `raw2mq -j` publishes is counted as an error and does no harm.
    publish(&mut tcp, "win/data", br#"{"t":[26,1,1,0,0,0],"n":1}"#);
    // A message larger than rumqttc accepts by default: 0A01 after 20 KB of unmapped channels.
    let wide = second_block(1, start, TzOffset::UTC);
    let mut large = wide[..6].to_vec();
    while large.len() < 20_000 {
        large.extend([0x0B, 0x01]);
        large.extend(&wide[8..]);
    }
    large.extend(&wide[6..]);
    publish(&mut tcp, "win/data", &large);
    send(&mut tcp, start + 1..start + 10);
    wait_stream(sl_port, "IA", "AAA", &expected(1, start..start + 10));

    // The broker goes away, so wincrust has to connect and subscribe again.
    drop(tcp);
    crust.wait_log("receiver 'a': no connection to mqtt://127.0.0.1");
    let mut tcp = accept_subscriber(&broker, "win/data");
    send(&mut tcp, start + 10..start + 20);
    wait_stream(sl_port, "IA", "AAA", &expected(1, start..start + 20));

    crust.run(&["stop", "wincrust"]);
    crust.wait_log("errors=1 seedcrust=connected");
}
