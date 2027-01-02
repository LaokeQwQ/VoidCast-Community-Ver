//! Art-Net 4, ArtPoll / ArtPollReply and ArtSync. No active discovery,
//! broadcasts, fixture output, address programming or diagnostics.
//! https://art-net.org.uk/downloads/art-net.pdf (rev 1.4dp, pp.16–33,66–68)
#![cfg_attr(not(feature = "gpui-ui"), allow(dead_code))]
use super::*;
use std::collections::VecDeque;
use std::net::SocketAddrV4;
use std::time::SystemTime;

const MAX_BINDS: usize = 16;
const LEASE: Duration = Duration::from_secs(2);
const MIN_GAP: Duration = Duration::from_millis(20);
const PEER_GAP: Duration = Duration::from_secs(1);

fn header(data: &[u8], op: u16) -> bool {
    data.len() >= 14
        && data.starts_with(ARTNET_MAGIC)
        && data[8..10] == op.to_le_bytes()
        && u16::from_be_bytes([data[10], data[11]]) >= 14
}

impl HubState {
    pub(super) fn apply_sync(&mut self, packet: &[u8], source: IpAddr) {
        if packet.len() != 14 || !header(packet, 0x5200) || packet[12..] != [0, 0] {
            return;
        }
        self.dmx_events = self.dmx_events.saturating_add(1);
        if self.commands.len() >= MAX_QUEUED {
            self.dmx_overrun = true;
            return;
        }
        self.group_sizes.push(1);
        self.commands.push(NetSyncCommand::ArtSync {
            source,
            received: Instant::now(),
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Identity {
    oem: u16,
    esta: u16,
}

impl Identity {
    fn parse(oem: Option<&str>, esta: Option<&str>) -> Option<Self> {
        fn id(s: &str) -> Option<u16> {
            let digits = s.strip_prefix("0x").unwrap_or(s);
            if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u16::from_str_radix(digits, 16).ok()
        }
        let oem = id(oem?)?;
        if matches!(oem, 0 | 0xffff) {
            return None;
        }
        Some(Self {
            oem,
            esta: match esta {
                Some(code) => id(code)?,
                None => 0,
            },
        })
    }

    fn registered() -> Option<Self> {
        // Supplied by the release owner only after registry allocation.
        // No default OEM and no runtime override from an imported profile.
        Self::parse(
            option_env!("VOIDCAST_ARTNET_OEM"),
            option_env!("VOIDCAST_ARTNET_ESTA"),
        )
    }
}

#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn supported() -> bool {
    Identity::registered().is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Scope {
    ip: Ipv4Addr,
    prefix: u8,
    adapter: u32,
    project: u64,
}

impl Scope {
    fn host(self, ip: Ipv4Addr) -> bool {
        if !ip.is_private() || !self.ip.is_private() || !(8..=30).contains(&self.prefix) {
            return false;
        }
        let mask = u32::MAX << (32 - self.prefix);
        let addr = u32::from(ip);
        let subnet = u32::from(self.ip) & mask;
        addr & mask == subnet && addr != subnet && addr != (subnet | !mask)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Announcement {
    scope: Scope,
    id: Identity,
    // Each bind advertises exactly one subscribed output from the network
    // into the media server, including universes on different subnets.
    universes: [u16; MAX_BINDS],
    count: usize,
    preferred: Option<IpAddr>,
}

impl Announcement {
    #[cfg(any(feature = "gpui-ui", test))]
    pub(crate) fn new(
        adapter: &crate::network::Adapter,
        project: u64,
        router: &crate::dmx::DmxRouter,
    ) -> Option<Self> {
        Self::from_router(
            Scope {
                ip: adapter.ip,
                prefix: adapter.prefix,
                adapter: adapter.index,
                project,
            },
            Identity::registered()?,
            router,
        )
    }

    fn from_router(scope: Scope, id: Identity, router: &crate::dmx::DmxRouter) -> Option<Self> {
        if !scope.host(scope.ip) {
            return None;
        }
        let mut info = Self {
            scope,
            id,
            universes: [0; MAX_BINDS],
            count: 0,
            preferred: router.preferred_source(),
        };
        if info
            .preferred
            .is_some_and(|p| !matches!(p, IpAddr::V4(ip) if scope.host(ip) && ip != scope.ip))
        {
            return None;
        }
        for patch in router.patches() {
            let u = patch.binding.universe;
            if info.count > 0 && info.universes[info.count - 1] == u {
                continue;
            }
            *info.universes.get_mut(info.count)? = u;
            info.count += 1;
        }
        (info.count > 0).then_some(info)
    }

    fn request(self, data: &[u8], src: SocketAddr) -> Option<(SocketAddrV4, u16)> {
        let SocketAddr::V4(peer) = src else {
            return None;
        };
        if !header(data, 0x2000)
            || peer.port() != ARTNET_DEFAULT_PORT
            || *peer.ip() == self.scope.ip
            || !self.scope.host(*peer.ip())
            || self.preferred.is_some_and(|ip| ip != src.ip())
        {
            return None;
        }
        let mut mask = 0;
        let (lo, hi) = if data[12] & 0x20 != 0 {
            // A partial target range must not broaden a directed request.
            let hi = u16::from_be_bytes(data.get(14..16)?.try_into().ok()?);
            let lo = u16::from_be_bytes(data.get(16..18)?.try_into().ok()?);
            if hi > 0x7fff || lo > hi {
                return None;
            }
            (lo, hi)
        } else {
            (0, 0x7fff)
        };
        for (i, &u) in self.universes[..self.count].iter().enumerate() {
            if (lo..=hi).contains(&u) {
                mask |= 1u16 << i;
            }
        }
        (mask != 0).then_some((peer, mask))
    }

    fn reply(self, index: usize, counter: u64) -> [u8; 239] {
        let u = self.universes[index];
        let mut b = [0u8; 239];
        b[..8].copy_from_slice(ARTNET_MAGIC);
        b[8..10].copy_from_slice(&0x2100u16.to_le_bytes());
        b[10..14].copy_from_slice(&self.scope.ip.octets());
        b[14..16].copy_from_slice(&ARTNET_DEFAULT_PORT.to_le_bytes());
        b[16] = env!("CARGO_PKG_VERSION_MINOR").parse().unwrap_or(0);
        b[17] = env!("CARGO_PKG_VERSION_PATCH").parse().unwrap_or(0);
        b[18] = (u >> 8) as u8;
        b[19] = ((u >> 4) & 0xf) as u8;
        b[20..22].copy_from_slice(&self.id.oem.to_be_bytes());
        b[23] = 0x10; // operator selects addresses locally
        b[24..26].copy_from_slice(&self.id.esta.to_le_bytes());
        write_cstr(&mut b[26..44], &format!("VoidCast U{u}"));
        write_cstr(
            &mut b[44..108],
            concat!("VoidCast Studio ", env!("CARGO_PKG_VERSION")),
        );
        write_cstr(
            &mut b[108..172],
            &format!("#0001 [{:04}] Visual input U{u}", counter % 10000),
        );
        b[173] = 1;
        b[174] = 0x80; // output FROM Art-Net into a virtual DMX port
        b[190] = (u & 0xf) as u8; // SwOut, no SwIn or physical output claim
        b[200] = 2; // StMedia
        b[207..211].copy_from_slice(&self.scope.ip.octets());
        b[211] = index as u8 + 1;
        b[212] = 0x08; // 15-bit Port-Address
        b[213] = 0xb0; // no RDM, background discovery disabled
        b[227] = 44;
        b
    }
}

struct Request {
    address: SocketAddrV4,
    mask: u16,
    due: Instant,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct Discovery {
    lease: Option<(Announcement, Instant)>,
    pending: VecDeque<Request>,
    recent: VecDeque<(Ipv4Addr, Instant)>,
    last_send: Option<Instant>,
    pub(super) sent: u64,
}

impl Discovery {
    fn current(&self, now: Instant) -> Option<Announcement> {
        self.lease
            .filter(|(_, at)| now.saturating_duration_since(*at) < LEASE)
            .map(|(info, _)| info)
    }

    fn configure(&mut self, next: Option<Announcement>, explicit: bool, now: Instant) -> bool {
        let old = self.current(now);
        // Automatic refresh may update the mapped Universes, never re-arm
        // a new project, a changed adapter or an expired UI lease.
        let next = next.filter(|n| explicit || old.is_some_and(|o| o.scope == n.scope));
        if next != old || next.is_none() {
            self.pending.clear();
        }
        self.lease = next.map(|n| (n, now));
        next.is_some()
    }

    pub(super) fn poll(&mut self, data: &[u8], peer: SocketAddr, now: Instant) {
        let Some((address, mask)) = self.current(now).and_then(|info| info.request(data, peer))
        else {
            return;
        };
        self.recent
            .retain(|(_, at)| now.saturating_duration_since(*at) < PEER_GAP);
        if self.pending.len() >= 4
            || self.recent.len() >= 8
            || self.recent.iter().any(|(ip, _)| ip == address.ip())
            || self.pending.iter().any(|p| p.address == address)
        {
            return;
        }
        self.recent.push_back((*address.ip(), now));
        let ticks = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let jitter =
            Duration::from_millis(15 + u64::from((ticks ^ u32::from(*address.ip())) % 170));
        self.pending.push_back(Request {
            address,
            mask,
            due: now + jitter,
            expires: now + Duration::from_secs(2),
        });
    }

    fn flush(&mut self, now: Instant, send: impl FnOnce(&[u8], SocketAddrV4) -> bool) {
        if self.pending.is_empty() {
            return;
        }
        let Some(info) = self.current(now) else {
            self.pending.clear();
            return;
        };
        if self
            .last_send
            .is_some_and(|t| now.saturating_duration_since(t) < MIN_GAP)
        {
            return;
        }
        self.pending.retain(|p| p.expires > now);
        let Some(i) = self.pending.iter().position(|p| p.due <= now) else {
            return;
        };
        let Some(mut p) = self.pending.remove(i) else {
            return;
        };
        let index = p.mask.trailing_zeros() as usize;
        p.mask &= p.mask - 1;
        self.last_send = Some(now);
        if send(&info.reply(index, self.sent.wrapping_add(1)), p.address) {
            self.sent = self.sent.saturating_add(1);
            if p.mask != 0 {
                self.pending.push_back(p);
            }
        }
    }

    pub(super) fn reply_due(&mut self, socket: &UdpSocket, now: Instant) {
        if self.pending.is_empty() {
            return;
        }
        let Some((info, _)) = self.lease else {
            return;
        };
        self.flush(now, |packet, peer| {
            let expected = SocketAddr::from((info.scope.ip, ARTNET_DEFAULT_PORT));
            socket.local_addr().ok() == Some(expected)
                && socket.set_ttl(1).is_ok()
                && socket.send_to(packet, peer).ok() == Some(packet.len())
        });
    }
}

#[cfg(feature = "gpui-ui")]
impl RealNetSyncHub {
    pub(crate) fn discovery_active(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|hub| hub.discovery.current(Instant::now()).is_some())
    }

    pub(crate) fn set_discovery(&self, next: Option<Announcement>, explicit: bool) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let next = next.filter(|_| {
            self.ports.artnet_6454.bound_port() == Some(ARTNET_DEFAULT_PORT)
                && self.running.load(Ordering::Relaxed)
                && self.thread.as_ref().is_some_and(|h| !h.is_finished())
        });
        state.discovery.configure(next, explicit, Instant::now())
    }
}

#[cfg(test)]
mod tests;
