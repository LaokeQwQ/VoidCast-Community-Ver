//! Passive host-interface counters, not an NDI payload or available-bandwidth estimate.
//! Sampling never opens a connection and never runs in a render callback.

use std::{
    collections::{BTreeMap, VecDeque},
    net::Ipv4Addr,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

const PERIOD: Duration = Duration::from_secs(1);
const STALE: Duration = Duration::from_secs(5);
const PEAK_WINDOW: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
pub(in crate::gpui_app) struct Sample {
    pub(super) from: Instant,
    pub(super) to: Instant,
    pub rx_mbps: f64,
    pub tx_mbps: f64,
    pub speed_mbps: Option<f64>,
    pub adapters: usize,
    pub peak_rx_mbps: f64,
    pub peak_tx_mbps: f64,
}

#[derive(Default)]
pub(in crate::gpui_app) struct Meter {
    worker: Option<Worker>,
    retry_after: Option<Instant>,
}

// Some monotonic clocks pause in system sleep. Never divide post-resume counters
// by a pre-sleep interval, even if the monotonic gap appears to be one second.
#[derive(Clone, Copy)]
struct Stamp {
    steady: Instant,
    wall: SystemTime,
}

impl Stamp {
    fn now() -> Self {
        Self {
            steady: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn since(self, prior: Self) -> Option<Duration> {
        let elapsed = self.steady.checked_duration_since(prior.steady)?;
        let wall = self.wall.duration_since(prior.wall).ok()?;
        (elapsed < STALE && wall < STALE && elapsed.abs_diff(wall) < PERIOD).then_some(elapsed)
    }
}

#[derive(Clone)]
struct Feed {
    ip: Ipv4Addr,
    latest: Arc<Mutex<Option<(Stamp, Sample)>>>,
}

impl Feed {
    fn new(ip: Ipv4Addr) -> Self {
        Self {
            ip,
            latest: Arc::default(),
        }
    }

    fn read(&self, now: Stamp) -> Option<Sample> {
        let (stamp, value) = (*self.latest.try_lock().ok()?)?;
        now.since(stamp).map(|_| value)
    }
}

struct Worker {
    feed: Feed,
    change: mpsc::Sender<Feed>,
    handle: thread::JoinHandle<()>,
}

impl Meter {
    pub(in crate::gpui_app) fn update(&mut self, enabled: bool, ip: Ipv4Addr) {
        if !enabled {
            // Dropping the sole sender wakes the worker; dropping a handle never joins.
            self.worker = None;
            self.retry_after = None;
            return;
        }
        if let Some(worker) = self.worker.as_mut() {
            if !worker.handle.is_finished() {
                if worker.feed.ip != ip {
                    // Replace, don't clear: a late result cannot cross an A -> B -> A switch.
                    worker.feed = Feed::new(ip);
                    let _ = worker.change.send(worker.feed.clone());
                }
                return;
            }
            self.worker = None;
        }
        let now = Instant::now();
        if self.retry_after.is_some_and(|retry| now < retry) {
            return;
        }
        self.retry_after = Some(now + PERIOD);
        let feed = Feed::new(ip);
        let initial = feed.clone();
        let (change, changes) = mpsc::channel();
        if let Ok(handle) = thread::Builder::new()
            .name("ndi-interface-meter".into())
            .spawn(move || run(initial, changes))
        {
            self.worker = Some(Worker {
                feed,
                change,
                handle,
            });
        }
    }

    pub(super) fn sample_for(&self, ip: Ipv4Addr) -> Option<Sample> {
        self.worker
            .as_ref()
            .filter(|w| w.feed.ip == ip)?
            .feed
            .read(Stamp::now())
    }

    pub(in crate::gpui_app) fn sample(&self) -> Option<Sample> {
        self.worker.as_ref()?.feed.read(Stamp::now())
    }
}

fn run(mut feed: Feed, changes: mpsc::Receiver<Feed>) {
    let mut tracker = Tracker::default();
    loop {
        let started = Stamp::now();
        let rows = snapshot(feed.ip);
        let now = Stamp::now();
        let result = if now.since(started).is_none_or(|delay| delay >= PERIOD)
            || (!feed.ip.is_unspecified() && rows.len() != 1)
        {
            tracker = Tracker::default();
            None
        } else {
            tracker.push(now, rows)
        };
        if let Ok(mut latest) = feed.latest.lock() {
            *latest = result.map(|value| (now, value));
        }
        match changes.recv_timeout(PERIOD.saturating_sub(started.steady.elapsed())) {
            Ok(next) => {
                feed = changes.try_iter().last().unwrap_or(next);
                tracker = Tracker::default();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn matches_ip(selected: Ipv4Addr, address: Ipv4Addr) -> bool {
    !address.is_unspecified()
        && !address.is_loopback()
        && !address.is_multicast()
        && !address.is_broadcast()
        && (selected.is_unspecified() || selected == address)
}

// One row per OS interface, even when multiple IPv4 aliases match.
type Snapshot = BTreeMap<(u64, u128), Counters>;

#[derive(Clone, Copy)]
struct Counters {
    rx: u64,
    tx: u64,
    speed_bps: Option<u64>,
}

fn link_speed(rx: u64, tx: u64) -> Option<u64> {
    // No single capacity for asymmetric links. Some drivers use all-one sentinels.
    (rx == tx && (1_000_000..=1_600_000_000_000).contains(&rx) && rx != u32::MAX as u64)
        .then_some(rx)
}

#[derive(Default)]
struct Tracker {
    previous: Option<(Stamp, Snapshot)>,
    peaks: VecDeque<(Instant, f64, f64)>,
}

impl Tracker {
    fn push(&mut self, now: Stamp, rows: Snapshot) -> Option<Sample> {
        if rows.is_empty() || rows.values().any(|r| r.rx == u64::MAX || r.tx == u64::MAX) {
            *self = Self::default();
            return None;
        }
        let (then, before) = self.previous.replace((now, rows))?;
        let rows = &self.previous.as_ref()?.1;
        let elapsed = now.since(then).unwrap_or_default();
        if elapsed < PERIOD / 2 || !before.keys().eq(rows.keys()) {
            self.peaks.clear();
            return None;
        }

        let mut rx = 0.0;
        let mut tx = 0.0;
        let mut speed_mbps = None;
        let factor = 8.0 / (elapsed.as_secs_f64() * 1_000_000.0);
        for (old, new) in before.values().zip(rows.values()) {
            let delta = |after: u64, prior| after.checked_sub(prior).map(|n| n as f64 * factor);
            let Some((down, up)) = delta(new.rx, old.rx).zip(delta(new.tx, old.tx)) else {
                // Quarantine a transient reset: a restored lifetime counter is not a burst.
                *self = Self::default();
                return None;
            };
            let speed = new
                .speed_bps
                .filter(|v| old.speed_bps == Some(*v))
                .map(|v| v as f64 / 1e6);
            // Allow driver batching, but reject implausible jumps per interface.
            if down.max(up) > speed.unwrap_or(1_600_000.0) * 2.0 + 10.0 {
                *self = Self::default();
                return None;
            }
            rx += down;
            tx += up;
            if rows.len() == 1 {
                speed_mbps = speed;
            }
        }
        self.peaks
            .retain(|(at, _, _)| now.steady.saturating_duration_since(*at) < PEAK_WINDOW);
        self.peaks.push_back((now.steady, rx, tx));
        let (peak_rx_mbps, peak_tx_mbps) = self
            .peaks
            .iter()
            .fold((0.0_f64, 0.0_f64), |(down, up), &(_, r, t)| {
                (down.max(r), up.max(t))
            });
        Some(Sample {
            from: then.steady,
            to: now.steady,
            rx_mbps: rx,
            tx_mbps: tx,
            speed_mbps,
            adapters: rows.len(),
            peak_rx_mbps,
            peak_tx_mbps,
        })
    }
}

#[cfg(windows)]
fn snapshot(selected: Ipv4Addr) -> Snapshot {
    use std::{collections::BTreeSet, ptr, slice};
    use windows::Win32::{
        Foundation::NO_ERROR,
        NetworkManagement::{
            IpHelper::{
                FreeMibTable, GetIfTable2, GetUnicastIpAddressTable, IF_TYPE_SOFTWARE_LOOPBACK,
                MIB_IF_ROW2, MIB_UNICASTIPADDRESS_ROW,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, IpDadStateDeprecated, IpDadStatePreferred},
    };

    struct Table<T>(*mut T);
    impl<T> Drop for Table<T> {
        fn drop(&mut self) {
            // SAFETY: each successful IP Helper allocation has exactly one owner.
            unsafe { FreeMibTable(self.0.cast()) };
        }
    }

    let mut rows = Snapshot::new();
    // SAFETY: IP Helper returns variable-length tables; form slices from the first
    // row's raw address, bounded by NumEntries and never retained past Table::drop.
    unsafe {
        let mut addresses = ptr::null_mut();
        if GetUnicastIpAddressTable(AF_INET, &mut addresses) != NO_ERROR || addresses.is_null() {
            return rows;
        }
        let addresses = Table(addresses);
        let mut eligible = BTreeSet::new();
        for row in slice::from_raw_parts(
            ptr::addr_of!((*addresses.0).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*addresses.0).NumEntries as usize,
        ) {
            if row.Address.si_family != AF_INET
                || !(row.DadState == IpDadStatePreferred || row.DadState == IpDadStateDeprecated)
            {
                continue;
            }
            let ip = Ipv4Addr::from(row.Address.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
            if matches_ip(selected, ip) {
                eligible.insert(row.InterfaceLuid.Value);
            }
        }
        let mut interfaces = ptr::null_mut();
        if eligible.is_empty() || GetIfTable2(&mut interfaces) != NO_ERROR || interfaces.is_null() {
            return rows;
        }
        let interfaces = Table(interfaces);
        for row in slice::from_raw_parts(
            ptr::addr_of!((*interfaces.0).Table).cast::<MIB_IF_ROW2>(),
            (*interfaces.0).NumEntries as usize,
        ) {
            let id = row.InterfaceLuid.Value;
            if row.OperStatus != IfOperStatusUp
                || row.Type == IF_TYPE_SOFTWARE_LOOPBACK
                || !eligible.contains(&id)
            {
                continue;
            }
            // MIB_IF_ROW2.HardwareInterface: virtual NICs often publish placeholder rates.
            let hardware = row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
            rows.insert(
                (id, row.InterfaceGuid.to_u128()),
                Counters {
                    rx: row.InOctets,
                    tx: row.OutOctets,
                    speed_bps: if hardware {
                        link_speed(row.ReceiveLinkSpeed, row.TransmitLinkSpeed)
                    } else {
                        None
                    },
                },
            );
        }
    }
    rows
}

#[cfg(target_os = "macos")]
fn snapshot(selected: Ipv4Addr) -> Snapshot {
    use std::{collections::BTreeSet, ptr};

    struct Addresses(*mut libc::ifaddrs);
    impl Drop for Addresses {
        fn drop(&mut self) {
            // SAFETY: owned non-null list returned by getifaddrs.
            unsafe { libc::freeifaddrs(self.0) };
        }
    }

    let rows = Snapshot::new();
    let mut eligible = BTreeMap::<u64, BTreeSet<Ipv4Addr>>::new();
    // SAFETY: iterate only the live OS list and check family before casting.
    unsafe {
        let mut list = ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 || list.is_null() {
            return rows;
        }
        let list = Addresses(list);
        let mut next = list.0;
        while !next.is_null() {
            let item = &*next;
            next = item.ifa_next;
            if item.ifa_addr.is_null()
                || item.ifa_name.is_null()
                || (*item.ifa_addr).sa_family as i32 != libc::AF_INET
            {
                continue;
            }
            let ipv4 = &*item.ifa_addr.cast::<libc::sockaddr_in>();
            let address = Ipv4Addr::from(ipv4.sin_addr.s_addr.to_ne_bytes());
            if matches_ip(selected, address) {
                let id = libc::if_nametoindex(item.ifa_name);
                if id != 0 {
                    eligible.entry(u64::from(id)).or_default().insert(address);
                }
            }
        }
    }
    if eligible.is_empty() {
        return rows;
    }

    // The old getifaddrs counters wrap at 4 GiB. NET_RT_IFLIST2 gives 64-bit octets.
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut size = 0;
    let mut bytes = Vec::<u8>::new();
    // SAFETY: query the size first, then bound the kernel write by the buffer length.
    unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as _,
            ptr::null_mut(),
            &mut size,
            ptr::null_mut(),
            0,
        ) != 0
            || size == 0
            || size > 16 * 1024 * 1024
        {
            return rows;
        }
        bytes.resize(size, 0);
        if libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as _,
            bytes.as_mut_ptr().cast(),
            &mut size,
            ptr::null_mut(),
            0,
        ) != 0
            || size > bytes.len()
        {
            return rows;
        }
    }

    mac_rows(&eligible, &bytes[..size])
}

#[cfg(target_os = "macos")]
fn mac_rows(
    eligible: &BTreeMap<u64, std::collections::BTreeSet<Ipv4Addr>>,
    mut rest: &[u8],
) -> Snapshot {
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::mem::size_of;

    let mut rows = Snapshot::new();
    while !rest.is_empty() {
        if rest.len() < 4 {
            return Snapshot::new();
        }
        let len = u16::from_ne_bytes([rest[0], rest[1]]) as usize;
        if len < 4 || len > rest.len() {
            return Snapshot::new();
        }
        let (msg, tail) = rest.split_at(len);
        rest = tail;
        if msg[3] as i32 != libc::RTM_IFINFO2 {
            continue;
        }
        if len < size_of::<libc::if_msghdr2>() {
            return Snapshot::new();
        }
        // SAFETY: the full, integer-only RTM_IFINFO2 header fits in this message.
        let info = unsafe { msg.as_ptr().cast::<libc::if_msghdr2>().read_unaligned() };
        let id = u64::from(info.ifm_index);
        let required = libc::IFF_UP | libc::IFF_RUNNING;
        let Some(addresses) = eligible.get(&id) else {
            continue;
        };
        if info.ifm_flags & (required | libc::IFF_LOOPBACK) != required {
            continue;
        }
        let data = info.ifm_data;
        // ifi_lastchange can advance every second on a busy Mac even while
        // link state, IPv4 assignments and 64-bit counters remain continuous.
        // One volatile key would discard the whole automatic interface set.
        // Track the OS index, link type and ordered set of matching addresses
        // instead. Only the in-process comparison key survives this snapshot.
        let mut key = DefaultHasher::new();
        addresses.hash(&mut key);
        let identity = (u128::from(data.ifi_type) << 64) | u128::from(key.finish());
        rows.insert(
            (id, identity),
            Counters {
                rx: data.ifi_ibytes,
                tx: data.ifi_obytes,
                // Only trust the advertised capacity of Ethernet / 802.11 interfaces.
                speed_bps: if matches!(data.ifi_type, 6 | 71) {
                    link_speed(data.ifi_baudrate, data.ifi_baudrate)
                } else {
                    None
                },
            },
        );
    }
    rows
}

#[cfg(target_os = "linux")]
fn snapshot(selected: Ipv4Addr) -> Snapshot {
    use std::{fs, net::IpAddr, path::Path};
    let mut rows = Snapshot::new();
    let networks = sysinfo::Networks::new_with_refreshed_list();
    for (name, nic) in &networks {
        if !nic
            .ip_networks()
            .iter()
            .any(|n| matches!(n.addr, IpAddr::V4(ip) if matches_ip(selected, ip)))
        {
            continue;
        }
        let base = Path::new("/sys/class/net").join(name);
        let read = |key: &str| fs::read_to_string(base.join(key)).ok();
        if !read("operstate").is_some_and(|state| state.trim() == "up") {
            continue;
        }
        let number = |key| read(key)?.trim().parse::<u64>().ok();
        let Some(id) = number("ifindex") else {
            continue;
        };
        let speed_bps = if base.join("device").exists() {
            number("speed")
                .and_then(|n| n.checked_mul(1_000_000))
                .and_then(|v| link_speed(v, v))
        } else {
            None
        };
        let mac = nic
            .mac_address()
            .0
            .into_iter()
            .fold(0u128, |bits, byte| (bits << 8) | u128::from(byte));
        rows.insert(
            (id, mac),
            Counters {
                rx: nic.total_received(),
                tx: nic.total_transmitted(),
                speed_bps,
            },
        );
    }
    rows
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn snapshot(_: Ipv4Addr) -> Snapshot {
    Snapshot::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Stamp {
        fn after(self, delay: Duration) -> Self {
            Self {
                steady: self.steady + delay,
                wall: self.wall + delay,
            }
        }
    }

    fn one(rx: u64, tx: u64) -> Snapshot {
        Snapshot::from([(
            (1, 10),
            Counters {
                rx,
                tx,
                speed_bps: Some(1_000_000_000),
            },
        )])
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_link_activity_does_not_discard_valid_intervals_or_mask_rebinding() {
        use std::collections::BTreeSet;
        use std::mem::{offset_of, size_of};

        // Two RTM_IFINFO2 records, with a moving change timestamp on only the
        // second interface. Neither a real network nor an SDK is required.
        fn row(id: u16, changed: i32, bytes: u64, running: bool) -> Vec<u8> {
            type Header = libc::if_msghdr2;
            type Data = libc::if_data64;
            let length = size_of::<Header>();
            let mut raw = vec![0; length];
            raw[..2].copy_from_slice(&(length as u16).to_ne_bytes());
            raw[3] = libc::RTM_IFINFO2 as u8;
            let flags = libc::IFF_UP | if running { libc::IFF_RUNNING } else { 0 };
            let index = offset_of!(Header, ifm_index);
            let state = offset_of!(Header, ifm_flags);
            raw[index..index + 2].copy_from_slice(&id.to_ne_bytes());
            raw[state..state + 4].copy_from_slice(&flags.to_ne_bytes());
            let data = &mut raw[offset_of!(Header, ifm_data)..];
            data[offset_of!(Data, ifi_type)] = 6;
            let input = offset_of!(Data, ifi_ibytes);
            let stamp = offset_of!(Data, ifi_lastchange);
            data[input..input + 8].copy_from_slice(&bytes.to_ne_bytes());
            data[stamp..stamp + 4].copy_from_slice(&changed.to_ne_bytes());
            raw
        }

        let addrs = |v| BTreeSet::from([Ipv4Addr::new(192, 0, 2, v)]);
        let mut eligible = BTreeMap::from([(1, addrs(1)), (2, addrs(2))]);
        let rows = |n: u64, up| {
            let mut a = row(1, 0, n * 125_000, true);
            a.extend(row(2, n as i32, n * 250_000, up));
            a
        };
        let mut tracker = Tracker::default();
        let start = Stamp::now();
        let mut push = |n: u32, addresses: &_, up| {
            tracker.push(
                start.after(PERIOD * n),
                mac_rows(addresses, &rows(n.into(), up)),
            )
        };
        assert!(push(0, &eligible, true).is_none());
        for n in 1..=12 {
            let sample = push(n, &eligible, true).unwrap();
            assert_eq!(sample.adapters, 2);
            assert_eq!(sample.rx_mbps, 3.);
        }
        eligible.insert(2, addrs(3));
        assert!(push(13, &eligible, true).is_none());
        assert_eq!(push(14, &eligible, true).unwrap().rx_mbps, 3.);
        assert!(push(15, &eligible, false).is_none());
        assert_eq!(push(16, &eligible, false).unwrap().rx_mbps, 1.);
        assert!(push(17, &eligible, true).is_none());
        assert_eq!(push(18, &eligible, true).unwrap().rx_mbps, 3.);
        let mut truncated = rows(19, true);
        truncated.pop();
        assert!(mac_rows(&eligible, &truncated).is_empty());
    }

    #[test]
    #[ignore = "requires an active IPv4 adapter; reads OS counters only"]
    fn native_interface_meter_releases_its_feed() {
        let ip = Ipv4Addr::UNSPECIFIED;
        let mut meter = Meter::default();
        let start = Instant::now();
        meter.update(true, ip);
        let sample = loop {
            if let Some(sample) = meter.sample_for(ip) {
                break sample;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no adapter sample"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(sample.adapters > 0 && sample.to > sample.from);
        for value in [
            sample.rx_mbps,
            sample.tx_mbps,
            sample.peak_rx_mbps,
            sample.peak_tx_mbps,
        ] {
            assert!(value.is_finite() && value >= 0.);
        }
        assert!(sample.peak_rx_mbps >= sample.rx_mbps);
        assert!(sample.peak_tx_mbps >= sample.tx_mbps);
        eprintln!(
            "{} adapters; rx {:.2} tx {:.2} Mbps",
            sample.adapters, sample.rx_mbps, sample.tx_mbps
        );
        meter.update(false, ip);
        assert!(meter.worker.is_none() && meter.sample().is_none());
    }

    #[test]
    fn addresses_match_exactly_or_use_eligible_ipv4() {
        let ip = Ipv4Addr::new(192, 0, 2, 11);
        let other = Ipv4Addr::new(192, 0, 2, 12);
        assert!(matches_ip(ip, ip));
        assert!(!matches_ip(ip, other));
        assert!(matches_ip(Ipv4Addr::UNSPECIFIED, other));
        for address in [
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::BROADCAST,
            Ipv4Addr::new(224, 0, 0, 1),
        ] {
            assert!(!matches_ip(Ipv4Addr::UNSPECIFIED, address));
            assert!(!matches_ip(address, address));
        }
    }

    #[test]
    fn rates_use_actual_elapsed_time_and_an_unambiguous_capacity() {
        let mut tracker = Tracker::default();
        let start = Stamp::now();
        assert!(tracker.push(start, one(100, 100)).is_none());
        let sample = tracker
            .push(
                start.after(Duration::from_millis(1250)),
                one(1_250_100, 2_500_100),
            )
            .unwrap();
        assert!((sample.rx_mbps - 8.0).abs() < 1e-6);
        assert!((sample.tx_mbps - 16.0).abs() < 1e-6);
        assert_eq!(sample.speed_mbps, Some(1000.0));
        assert_eq!(sample.adapters, 1);
        for bad in [0, u32::MAX as u64, u64::MAX] {
            assert_eq!(link_speed(bad, bad), None);
        }
        assert_eq!(link_speed(100_000_000, 1_000_000_000), None);
        assert_eq!(
            link_speed(2_500_000_000, 2_500_000_000),
            Some(2_500_000_000)
        );
    }

    #[test]
    fn peaks_are_simultaneous_totals_and_roll_off_after_ten_seconds() {
        let start = Stamp::now();
        let mut tracker = Tracker::default();
        for n in 0..=12 {
            let mut rows = one(if n >= 1 { 2_000_000 } else { 0 }, 0);
            let other = Counters {
                rx: if n >= 2 { 1_000_000 } else { 0 },
                tx: if n >= 2 { 4_000_000 } else { 0 },
                speed_bps: Some(1_000_000_000),
            };
            rows.insert((2, 20), other);
            rows.insert((2, 20), other); // second alias, same OS interface
            let result = tracker.push(start.after(PERIOD * n), rows);
            if n == 0 {
                assert!(result.is_none());
                continue;
            }
            let sample = result.unwrap();
            assert_eq!(sample.adapters, 2);
            assert_eq!(sample.speed_mbps, None);
            assert_eq!(
                sample.peak_rx_mbps,
                match n {
                    1..=10 => 16.0,
                    11 => 8.0,
                    _ => 0.0,
                }
            );
            assert_eq!(
                sample.peak_tx_mbps,
                if (2..=11).contains(&n) { 32.0 } else { 0.0 }
            );
        }
    }

    #[test]
    fn resets_and_counter_glitches_do_not_create_recovery_spikes() {
        let start = Stamp::now();
        for bad in [one(0, 0), one(u64::MAX, 1), one(1_000_000_000, 1)] {
            let mut tracker = Tracker::default();
            tracker.push(start, one(50_000_000, 1));
            assert!(tracker.push(start.after(PERIOD), bad).is_none());
            assert!(
                tracker
                    .push(start.after(PERIOD * 2), one(51_000_000, 1))
                    .is_none()
            );
            let sample = tracker
                .push(start.after(PERIOD * 3), one(52_000_000, 1))
                .unwrap();
            assert_eq!(sample.peak_rx_mbps, 8.0);
        }
    }

    #[test]
    fn adapter_replacement_and_suspend_require_a_new_baseline() {
        let start = Stamp::now();
        let mut tracker = Tracker::default();
        tracker.push(start, one(0, 0));
        tracker
            .push(start.after(PERIOD), one(12_000_000, 0))
            .unwrap();
        let replaced = |rx| {
            Snapshot::from([(
                (1, 11),
                Counters {
                    rx,
                    tx: 0,
                    speed_bps: None,
                },
            )])
        };
        assert!(
            tracker
                .push(start.after(PERIOD * 2), replaced(100_000_000))
                .is_none()
        );
        let stable = tracker
            .push(start.after(PERIOD * 3), replaced(100_000_000))
            .unwrap();
        assert_eq!(stable.peak_rx_mbps, 0.0);
        assert_eq!(stable.speed_mbps, None);
        assert!(
            tracker
                .push(start.after(PERIOD * 8), replaced(200_000_000))
                .is_none()
        );
        let mut wake = start.after(PERIOD * 9);
        wake.wall += Duration::from_secs(300);
        assert!(tracker.push(wake, replaced(300_000_000)).is_none());
        assert!(tracker.push(wake.after(PERIOD), Snapshot::new()).is_none());
        assert!(tracker.push(wake.after(PERIOD * 2), one(10, 0)).is_none());
    }

    #[test]
    fn stale_busy_and_replaced_feeds_never_publish_to_ui() {
        let mut tracker = Tracker::default();
        let start = Stamp::now();
        let now = start.after(PERIOD);
        tracker.push(start, one(0, 0));
        let sample = tracker.push(now, one(0, 0)).unwrap();
        let feed = Feed::new(Ipv4Addr::UNSPECIFIED);
        let replacement = Feed::new(feed.ip);
        let mut lock = feed.latest.lock().unwrap();
        *lock = Some((now, sample));
        assert!(feed.read(now).is_none());
        drop(lock);
        assert!(feed.read(now.after(PERIOD * 4)).is_some());
        assert!(feed.read(now.after(STALE)).is_none());
        assert!(replacement.read(now).is_none());
    }
}
