# Windows 本机状态共享 / Studio local tally

这是 Studio → VJ Deck 的**只读、低频状态快照**，不是 [TelemetryFrame64](IPC_PROTOCOL.md)、OSC 回执、帧流或屏端回传。调度器派发、Studio 活动列改变、本机输出就绪和外屏实际显示是不同事件。快照不含路径、素材名称、歌词或设备凭证。

This opt-in, one-way snapshot is separate from the 64-byte telemetry ABI. It reports local state, **not** a per-command acknowledgement or proof that a display received a frame. It contains no paths, clip titles, lyric text or device credentials.

## 使用与兼容 / Operation and compatibility

- 在 Windows 的同一登录会话中，在 Studio 编排模式按 F8 检查 OSC 7000 并开启本机状态共享；在 VJ Deck 按 F9 查看。关闭共享、重新绑定或退出 Studio 会撤销发布。本机状态不经过 UDP，不打开新的网络端口。排练不读取现场状态。
- The writer uses one named mapping: `Local\VoidCast.Studio.Tally.v1.{IPv4}.7000`. The name is a stable rendezvous key, **not** the payload version. The reader checks the exact local address first, then `0.0.0.0` only if the exact mapping is absent. A stale, malformed or unreadable mapping is a fault, not an absent publisher. Release the mapping after every poll.
- 两页工程（含改名、改色、调整层序的 v8）仍发布 **VCT1**。三至六页发布 **VCT2**。按工程实际分配页数计算，不能根据最高非空列推断。旧读端遇到 VCT2 会拒绝，不能把前 20 列当成完整工程。切换工程不需要更换映射名。
- Inspection JSON remains `version: 1`. A `show_version` of 1–7 implies two decks; if present, `deck_count` must equal 2. Version 8 requires `deck_count` = 2–6, including empty decks. Each deck has 10 columns. Public column and layer coordinates are one-based and independent of visual layer order.
- F6 场景库图集：每行 5 格，每格 256×144；宽 1280，高为页数 × 288。F7 的显式分镜计划仍为最多 20 帧、1280×576，帧内的列号可达当前工程上限。图集尺寸不是主画面尺寸。

## 线格式 / Wire layout

All offsets are decimal, ranges are inclusive, and integer fields are little-endian unless noted. The current writer reserves 160 bytes, zeroing any unused tail on every publication. Read exactly 128 bytes for VCT1 or 160 for VCT2. Never combine two partial samples.

| 偏移 / Offset | 类型 / Type | 含义 / Meaning |
|---|---|---|
| 0–3 | u32 | 序列锁 / seqlock: 0 = unavailable, odd = updating, nonzero even = published |
| 4–7 | ASCII | `VCT1` (128 bytes) or `VCT2` (160 bytes) |
| 8–15 | u64 | Windows `GetTickCount64()`, milliseconds, not wall time |
| 16–19 | u32 | 状态标志 / flags below |
| 20–23, 24–27 | 2 × u32 | Requested and locally ready masks: bit 0 stage window, 1 NDI, 2 Spout; ready must be a subset of requested |
| 28–31, 32–35 | 2 × u32 | 主画面 / Program width and height: each 64–8192 and area ≤ 4096 × 2160; transport-specific limits are separate |
| 36–39 | u32 | BPM × 100, inclusive 4000–24000 |
| 40–43, 44–47 | 2 × u32 | Master and crossfader × 1000, inclusive 0–1000 |
| 48–51 | 4 × u8 | L1–L4 活动列 / active columns, 0 = inactive; the scratch row is excluded |
| 52–83 | 32 bytes | Source file SHA-256 bytes; all zero when unavailable. The digest is not the state of unsaved edits. |
| 84–87 | u32 | Configured output delay, 0–4000 ms |
| 88–95, 96–103, 104–111 | 3 × u64 | OSC received, dropped and rejected counters; not per-cue confirmations |
| 112 | u8 | 离线槽位总数 / offline count, at most 4 × columns |
| 113 | u8 | External input layer mask, bits 0–3 = L1–L4 |
| 114–115, 120–127 | 10 bytes | C01–C20 离线掩码 / offline map, split around the address |
| 116–119 | 4 bytes | IPv4 octets in network order; must equal the mapping route |
| 128 | u8, VCT2 only | Actual column count: 30, 40, 50 or 60; VCT1 implies 20 |
| 129–148 | 20 bytes, VCT2 only | C21–C60 offline map. Bytes above the actual range must be zero. |
| 149–159 | VCT2 only | Reserved, zero |

**标志位 / Flags** (bit 0 first): On-Air, blackout, freeze, test card, emergency cut, dirty, preview FX, GPU protection black, transition, pending trim, project I/O busy, source hash present, targets changed, health details present. Bits 14–31 must be zero. Changed targets require both dirty and a source hash.

**离线位图 / Offline map**: 按 114–115、120–127、129–148 的顺序拼接。每字节低四位表示奇数列，高四位表示偶数列；各半字节从低到高依次对应 L1–L4。例：C21/L2 是偏移 129 的 `0x02`，C60/L4 是偏移 148 的 `0x80`。停放、手动歌词及本机音频输入不属于可远程触发的离线目标。

When flag 13 is set, the bit count of the concatenated map must equal byte 112. When clear, the map and live-input mask must be zero; only legacy VCT1 permits a count without details. A column launch checks every participating layer, while a direct clip checks only its own layer. Muted tracks do not block GO.

**整帧读取 / Consistent reads**: Studio publishes at most once per 250 ms. Read a nonzero even sequence, use a memory barrier, copy the complete frame, use a second barrier, then compare the sequence in the copy and the mapping to the original. Reject a changing sequence, mismatched length/magic, future timestamps and samples older than 2000 ms. Discard stale data instead of displaying it as current. A writer marks the sequence odd before changing the payload, publishes the next nonzero even sequence with release ordering and invalidates it with zero on close.

## 离线互操作回归 / Offline interoperability tests

在 Windows x64 的 **Pro 控制台源码根目录**运行。需要 .NET Framework 4.8 编译器、Rust 工具链、Studio 原生依赖与已缓存的 Cargo 依赖。脚本默认查找内嵌 `studio`，再查找同级 `VoidCast`。也可显式指定同版本 Community 源码。

```powershell
.\tools\test-local-tally.ps1 -StudioRepo .\studio
# Separate Community checkout:
.\tools\test-local-tally.ps1 -StudioRepo ..\VoidCast
```

The script compiles the actual C# reader and invokes the Rust pairing test against a random, private mapping. It does not open a production tally, send OSC, or start an output. A passing run prints `PASS paired local status`. The same mapping switches from VCT1 to VCT2 and back. Four temporary shows are saved, reopened and launched inside an offline workspace:

| 工程 / Show | 页数 / Decks | 触发并回读 / Readback | 主画面 / Program | Snapshot |
|---|---:|---|---|---|
| v7 | 2 | L1/C20 | 1920×1080 | VCT1 |
| v8 renamed | 2 | L1/C20 | 4096×1080 | VCT1 |
| v8 | 3 | L1/C21 | 1080×1920 | VCT2 |
| v8 | 6 | L1/C60 | 2160×4096 | VCT2 |

另测 C21、C30、C60 的离线位图及切回 VCT1 时的清空。配套控制台的 `VoidCast-VJ-Deck.exe --self-test` 使用本地守护程序做离线预检，检查跨页地址、超界拒绝、图集定位、截断帧、过期帧、越界位图、异常画幅及确认期间页数变化。通过这些测试不代表屏端或网络链路已做实机验证。
