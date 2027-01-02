//! No socket is created, no request is sent. Exercise the real responder
//! with a captured in-memory destination, synthetic identity and fake time.
use super::*;
use crate::dmx::{DmxPreset, DmxRouter};

fn info() -> Announcement {
    let mut router = DmxRouter::default();
    assert!(router.preset(DmxPreset::Faders, 0x1234, 1));
    assert!(router.preset(DmxPreset::Playback, 0x7fff, 1));
    Announcement::from_router(
        Scope {
            ip: Ipv4Addr::new(192, 168, 1, 17),
            prefix: 24,
            adapter: 2,
            project: 1,
        },
        Identity {
            oem: 0xcafe,
            esta: 0x5678,
        },
        &router,
    )
    .unwrap()
}
const POLL: &[u8] = b"Art-Net\0\0\x20\0\x0e\0\0";
fn peer() -> SocketAddr {
    SocketAddr::from(([192, 168, 1, 2], 6454))
}

#[test]
fn only_the_selected_private_subnet_can_request_actual_bindings() {
    let a = info();
    assert_eq!(a.request(POLL, peer()).unwrap().1, 3);
    for src in [
        "192.168.1.2:5000",
        "192.168.1.255:6454",
        "192.168.1.0:6454",
        "192.168.1.17:6454",
        "192.168.2.2:6454",
        "203.0.113.9:6454",
        "2.0.0.9:6454",
        "224.0.0.1:6454",
        "127.0.0.1:6454",
        "[::1]:6454",
    ] {
        assert!(a.request(POLL, src.parse().unwrap()).is_none(), "{src}");
    }
    assert!(a.request(&POLL[..13], peer()).is_none());
    let mut p = POLL.to_vec();
    p[11] = 13;
    assert!(a.request(&p, peer()).is_none());
    p[11] = 14;
    p[12] = 0x20;
    assert!(a.request(&p, peer()).is_none());
    p.extend([0x12, 0x34, 0x12, 0x34]);
    assert_eq!(a.request(&p, peer()).unwrap().1, 1);
    p[15] = 0x33;
    assert!(a.request(&p, peer()).is_none());
    p[14..18].copy_from_slice(&[0x7f, 0xff, 0x7f, 0xff]);
    assert_eq!(a.request(&p, peer()).unwrap().1, 2);
    p[14..18].copy_from_slice(&[1, 0, 0, 0]);
    assert!(a.request(&p, peer()).is_none());
    p[9] = 0x21;
    assert!(a.request(&p, peer()).is_none());
}

#[test]
fn registration_and_layout_cannot_be_invented_by_a_profile() {
    for id in [
        None,
        Some("0000"),
        Some("FFFF"),
        Some("xyz!"),
        Some("12"),
        Some("000ff"),
    ] {
        assert!(Identity::parse(id, None).is_none());
    }
    let a = info();
    assert_eq!(Identity::parse(Some("0xcafe"), Some("5678")), Some(a.id));
    assert_eq!(a.count, 2);
    let wire = a.reply(0, 10000);
    assert_eq!(&wire[..10], b"Art-Net\0\0\x21");
    assert_eq!(&wire[10..14], &[192, 168, 1, 17]);
    assert_eq!(&wire[14..16], &6454u16.to_le_bytes());
    assert_eq!(&wire[18..22], &[0x12, 3, 0xca, 0xfe]);
    assert_eq!(&wire[24..26], &[0x78, 0x56]);
    assert!(wire[26..44].starts_with(b"VoidCast U4660\0"));
    assert!(wire[108..172].starts_with(b"#0001 [0000]"));
    assert_eq!(&wire[172..178], &[0, 1, 0x80, 0, 0, 0]);
    assert_eq!(&wire[186..194], &[0, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(wire[200], 2);
    assert_eq!(&wire[207..213], &[192, 168, 1, 17, 1, 8]);
    assert_eq!(wire[227], 44);
    let second = a.reply(1, 2);
    assert_eq!(second[211], 2);
    assert_eq!(&second[44..108], &wire[44..108]);
    assert_eq!((second[18], second[19], second[190]), (127, 15, 15));
}

#[test]
fn default_off_throttled_session_lease_and_scope_renewal() {
    let now = Instant::now();
    let next = now + Duration::from_millis(200);
    let mut d = Discovery::default();
    d.poll(POLL, peer(), now);
    assert!(d.pending.is_empty());
    let mut a = info();
    assert!(!d.configure(Some(a), false, now));
    assert!(d.configure(Some(a), true, now));
    d.poll(POLL, peer(), now);
    d.poll(POLL, peer(), now);
    assert_eq!(d.pending.len(), 1);
    d.flush(now, |_, _| panic!("no immediate burst"));
    d.flush(next, |wire, addr| {
        assert_eq!(SocketAddr::V4(addr), peer());
        assert_eq!(wire, a.reply(0, 1));
        true
    });
    d.flush(next, |_, _| panic!("global throttle"));
    d.flush(next + MIN_GAP, |wire, _| {
        assert_eq!(wire, a.reply(1, 2));
        true
    });
    assert_eq!(d.sent, 2);
    d.poll(POLL, peer(), next + MIN_GAP);
    assert!(d.pending.is_empty());
    d.poll(POLL, peer(), now + PEER_GAP);
    assert_eq!(d.pending.len(), 1);
    a.scope.project += 1;
    assert!(!d.configure(Some(a), false, now + PEER_GAP));
    assert!(d.pending.is_empty());
    assert!(d.configure(Some(a), true, now + PEER_GAP));
    d.poll(POLL, peer(), now + 2 * PEER_GAP);
    d.flush(now + PEER_GAP + LEASE, |_, _| panic!("expired lease"));
    assert!(!d.configure(Some(a), false, now + PEER_GAP + LEASE));
}
