# VoidCast | DMX 虚拟灯具 · Receive-only fixtures

这些文件是 **VoidCast 接收映射**，不是控台厂商的灯库。仅把控台发送的 ArtDmx 变成画面操作，不向舞台灯具发送数据。两个文件任选其一。

These are **VoidCast input maps**, not vendor fixture libraries. Choose one file. It converts incoming ArtDmx into visual controls; it does not transmit to lights.

## 接线与检查 · Setup

1. 在网络设置选择控制网卡，确认 UDP 6454 正在监听。控台手动单播到这台电脑的网卡 IP。使用 Art-Net Port-Address **0**（Net 0 / Sub-Net 0 / Universe 0），起始地址 **1**。控台界面如从 1 编号，请核对实际发送的地址。
   Select the control adapter and verify UDP 6454 is listening. Configure unicast to the Studio host, Port-Address **0**, starting at channel **1**. On a one-based console check the address on the wire.
2. 先导出现有映射备份。设置 → 灯控与时间码 → 设备与预设 → 导入，核对并确认。导入会替换现有映射，但不会启用控台。可选定来源 IP；自动模式下每个 Universe 独立锁定首个来源 IP 与物理输入端口。
   Export a backup, import the selected JSON from Devices & presets in Lighting settings, review, then confirm. Import replaces the patch but leaves the desk in manual mode. Choose a sender IP or let each universe lock its first IP and physical input.
3. 先在手动模式下查看通道值。关闭实体输出或在排练机上测试，所有触发通道回零，再确认启用控台并移动推子。首次接收、重新启用和超过 2 秒断流后的第一帧只设基线；失联保持画面。尽量使用每秒至少两帧的周期刷新。
   Monitor values in Manual first. Use a rehearsal system without external output. Lower all triggers before arming, then move a fader. The first frame after arming or a gap over two seconds is a baseline only. Loss holds the picture. Use regular refresh, ideally at least twice per second.
4. 触发通道升至 128 或以上执行一次；降到 96 或以下才重新允许触发。用 DMX 暂停键接管。FX 主参数按当前效果范围换算，不解除旁通；FX 和速度遵循演出锁。若同包中有不可用目标，整包不执行。
   Trigger once at 128 or higher; return to 96 or lower to re-arm. Use the DMX pause control for manual takeover. FX parameters use the current effect's native range without clearing bypass. On Air locks FX and speed. An invalid target blocks that entire packet.

**DMX Learn**：8 位模式会搜索所选 Universe 中变化最大的通道。16 位模式请先选择粗调通道，核对显示的粗、细地址对，再推动对应推子；只验证该地址对的合并值，不会把细调误当成下一组粗调。变化至少 4 个刻度后确认候选，再添加映射。

**DMX Learn**: 8-bit mode searches the selected universe for the largest change. In 16-bit mode select the coarse slot first and check both displayed addresses. Only the combined value of that pair is tested, so a moving fine byte cannot shift the mapping. Move at least four counts, confirm the candidate and then add the map.

## 通道表 · Channel chart

| 参数 / Visual target | VoidCast-16 | VoidCast-32 |
|---|---|---|
| 节目总透明度 / Program master | 1 | 1–2 |
| A/B 交叉推子 / Crossfader | 2 | 3–4 |
| L1、L2、L3、L4 透明度 / Layer opacity | 3, 4, 5, 6 | 5–6, 7–8, 9–10, 11–12 |
| 节目 FX 第 1 槽强度 / Program FX 1 mix | 7 | 13–14 |
| 节目 FX 第 1 槽主参数 / Program FX 1 parameter | 8 | 15–16 |
| 选中片段速度 / Selected clip speed (0.1–4×) | — | 17–18 |
| 依次触发整列 1–8 / GO columns 1–8 | 9–16 | 19–26 |
| 逐层触发第 1 列片段 / First clip L1, L2, L3, L4 | — | 27, 28, 29, 30 |
| 预留 / Reserved | — | 31–32 |

VoidCast-32 的 1–18 为 9 组高低字节对（粗在前、细在后），其余单通道。每个配置是一个整体 footprint；调整起址时所有行使用同一起址，并保证整个灯具位于同一 Universe 的 1–512 内。JSON 的 offset、层号、列号和 FX 槽号从 0 起算，channel 从 1 起算。

On VoidCast-32, channels 1–18 are nine coarse/fine pairs, most significant byte first. All other controls are 8-bit. Each file describes one footprint. To readdress it, keep the same start for every row and the entire fixture within channels 1–512 of one universe. JSON offsets, rows, columns and rack slots are zero-based; channel is one-based.

## 同步与发现 · Sync and discovery

- **ArtSync**：默认收到 ArtDmx 就处理。各控台按来源 IP 独立同步。收到某来源的有效 DMX 和同源 ArtSync 后，该来源的各 Universe 在下次同步脉冲一起应用最后一帧。某个来源连续 4 秒无同步脉冲，只丢弃该来源未提交的帧，重新采基线后恢复直通。若短帧缺少某通道或细调字节，恢复时该参数先重新采基线。显示的通道值是最近收到的原始值，不表示指令已经执行。
- **ArtSync**: ArtDmx is immediate until the sender of an accepted universe provides a matching pulse. Each sender IP has an independent clock. The next pulse commits the latest frame of that sender’s buffered universes together. After four seconds without sync, only that sender’s pending frames are dropped and direct mode starts with a fresh baseline. Attributes missing from a short frame, including incomplete coarse/fine pairs, require a new baseline on return. A monitor reading shows input, not confirmation of a cue.
- **发现**：普通构建使用手动单播，不发送发现消息。已配置注册 OEM 的版本可在设备与预设中选择允许发现，仅当前会话有效。必须绑定指定私网控制网卡，有 1–16 个已映射的 Universe，并且控台与该网卡同子网。锁定来源 IP 后只答复该来源。若控台收不到回复，检查目标端口和实际绑定地址，改为手动单播即可；不要使用通配地址作为目标。
- **Discovery**: Use manual unicast on builds without a registered OEM. Registered builds allow session-only opt-in under Devices & presets. Select a private IPv4 control adapter, map 1–16 universes, and use a controller on the same subnet. A sender filter also limits replies to that IP. If discovery is unavailable or a directed broadcast does not reach the selected adapter, use its actual IP for manual unicast, not a wildcard address.
- 只对有效 ArtPoll 限频单播 ArtPollReply，源和目标端口均为 6454。以虚拟媒体服务器身份逐一声明当前已映射的 Universe；不公开节目内容、媒体路径、设备名或用户账号。不主动查找控台，不输出 ArtDmx，不修改设备地址。切换工程、重绑、急停、映射清空或控制页与监听器通信中断，均须重新开启发现。
- Replies are rate-limited, unicast ArtPollReply only, from and to UDP 6454. Each bound media-server port advertises one mapped universe, not the show's contents, media paths, machine name or accounts. Studio does not solicit controllers, transmit ArtDmx or program nodes. Changing projects, rebinding the interface, making an emergency cut, clearing the map or losing the UI lease requires a fresh opt-in.

### 发布配置 · Release configuration

取得该产品的 [OEM 分配号 / OEM assignment](https://art-net.org.uk/oem-code-zone/) 后，发布方在 **编译时** 设置 `VOIDCAST_ARTNET_OEM`，四位十六进制，可带 `0x`。如另有 ESTA 厂商号，可同样设置 `VOIDCAST_ARTNET_ESTA`。映射文件不能更改身份或开启发现。

Only after product registration, set `VOIDCAST_ARTNET_OEM` at **build time** to the assigned four hex digits (optional `0x` prefix). Supply `VOIDCAST_ARTNET_ESTA` in the same format if assigned. Imported profiles cannot activate discovery or set manufacturer identity.

[Art-Net 4 · ArtPoll / ArtPollReply](https://art-net.org.uk/downloads/art-net.pdf#page=27) · [ArtDmx / ArtSync](https://art-net.org.uk/downloads/art-net.pdf#page=74)

Art-Net™ Designed by and Copyright Artistic Licence Engineering Ltd
