# Community 插件：试用、制作和分享场景

[English](PLUGINS.md) · [市场目录](../marketplace/index.json) · [打包工具](../examples/plugin/look_pack.py) · [演出指南](vj-live.zh-CN.md)

**[下载 0.3.0 场景包](https://github.com/LaokeQwQ/VoidCast-Community-Ver/releases/tag/v0.3.0)。** 在发布页的 Assets 下选 `.voidpkg`，用发布页的校验清单核对 SHA-256。三套场景已随软件提供，想直接试用不用另下文件。

一套场景（Look）记录一列里各轨使用的内置生成器。它不含音视频文件，也不执行代码。试第一套场景时，先别接大屏。

## 第一次试用：Blue Hour

1. 给工程另存一份副本。回到**编排**，停止外送，等转场结束，退出引导练习。在素材矩阵上方选「预监」，再点目标空列中的一个空格。
2. 打开 **F7 → 插件 → 插件市场**，选 **Blue Hour**。如果拿到的是 `.voidpkg`，点「打开文件…」或拖入一个文件。核对编号、作者、版本、许可证和各层内容。卡片只供查看，不播放画面或声音。
3. 点**加入场景库**。已经存过就点「查看本机场景」。回到场景库，「我的」里能找到个人副本，「本机」还包括内置场景。可以搜名称、作者或标签。
4. 先看**放入空列**按钮上标的 Deck 和列号。当前页放不下时，目标可能在另一页。点下后只改编排，不切主画面，也不改工程 BPM。每个生成器需要一条素材轨或叠加轨。如果提示已重新分配，请先看各层落在哪条轨。
5. 在分镜里切换「看分层」和「试合成」。如果分镜没打开，右击列头选「预选整列」。想看单格动起来，先点「退出分镜」，再点素材名。**选了「直接播放」时，左键点列头会立即切换整列。** 不论哪种模式，数字键、MIDI 和 OSC 仍会直接触发。

**想保留原来的列？** 用「放入空列」，别点「替换所选列」。一旦确认替换，四格素材和单格效果都会清空，场景中标为 `null` 的轨道也不例外。没有空列时，先在工程副本里腾出位置。

| 场景 | 所需画面轨 | 排练时可以这样试 |
| --- | --- | --- |
| [Blue Hour](../marketplace/community.blue-hour/payload.json) · 86 BPM | 2 | 先留深色石柱，慢慢推入折射光，刚好照亮轮廓就停。 |
| [Mercury Fold](../marketplace/community.mercury-fold/payload.json) · 106 BPM | 2 | 让液态金属铺满底层。用八拍推近缎带，再让它沉回水面。 |
| [Vanishing Point](../marketplace/community.vanishing-point/payload.json) · 122 BPM | 3 | 用透视网格和悬浮石柱拉开纵深，等到下一乐句再引入缎带。 |

表里的 BPM 供检索参考。推子怎么走由你决定，包里没有录好的自动化。三套示例都没加频闪效果。上场前仍要在关闭外送时检查自己的叠层、效果和亮度。

## 导入后存在哪里，怎么撤回

打开插件包不会安装程序，也不会自动订阅更新。试新版前，请保留旧包和原工程。

| 内容 | 试用 | 撤回或移除 |
| --- | --- | --- |
| 场景 `look-v1` | 先加入场景库，再决定要不要放进工程。 | **F7 → 我的 → 删除**只删本机副本，不清理已排好的列。替换过整列，要恢复原编排就打开旧工程。 |
| 效果组 `rack-v1` 或 `.voidfx` | 「混合」只调副本。点「存为效果预设」不改当前效果。进**效果台 → 预设与保存 → 本机**预览。 | 放弃预览。需要清理副本，在本机预设中点「移除…」。移除预设不会撤回已应用的效果。 |
| 四拍乐句 `gesture-v1` | 点「放入空草稿」会直接进入乐句台。点「试演」，别点「播放」。它用你的垫子触发画面效果，没有音频采样。 | 保存前可撤销。已收藏的副本可以右键槽位，选「移除收藏…」。 |
| MIDI 映射 `controller-map` | 先备份现用映射。核对控制项，在 A–C 中挑一个空槽再确认。要切换当前映射，另按 **M** 载入。 | 按 **M** 重新载入原映射。此操作不清空刚才导入的槽位。 |

如果不能导入，先停止外送、退出练习并回到普通编排。打开文件失败时，有「返回上一个预览」就能回去继续看。摘要不符，请从可信来源重新获取原件，别直接改摘要。

## 分享自己的作品

- **保存一列**：选中含内置生成器的列，进 **F7 → 从列创建**，填名称、作者和用逗号分隔的标签，点「保存到我的场景」。只有生成器编号和场景信息会随包带走。文件、输入设备、歌词、效果与混合设置都留在本机。
- **发一个包**：选好场景，进**插件 → 从本机打包**，选来源，点「导出 .voidpkg」，用新文件名保存。重新打开看一遍卡片。客户端会按内容生成新编号，不沿用原发布者的清单、许可证或版本历史。保留原件和署名。
- **只有场景 JSON**：从 F7 点「导入 JSON」，别走插件文件入口。普通场景 JSON 就是下面示例里的 `content` 对象，没有外层封装。一次最多选 32 个文件，每个不超过 16 KiB。团队自备的 Hub 也能分享场景；发到团队 Hub 不会把插件提交到本仓库。

## 制作市场插件包

[仓库内的市场目录](../marketplace/index.json)目前只收录**场景**。其他几类文件可在 F7 本机交换。这是仓库内的清单，不是线上商店。F7 的离线示例随客户端交付，更新客户端后才会变。

在仓库根目录使用 Python 3.9 或更高版本。只需标准库，不用联网。请用新的输出文件名，工具不覆盖旧文件。

```sh
python examples/plugin/look_pack.py list
python examples/plugin/look_pack.py check
python examples/plugin/look_pack.py test
python examples/plugin/look_pack.py build community.blue-hour blue-hour.voidpkg
python examples/plugin/look_pack.py check blue-hour.voidpkg
```

最后一行会把整个文件与当前源码构建的包逐字节比较。其他能在 F7 打开的包，包括客户端自行导出的包，不一定能通过这项比较。

### 从示例改一套场景

1. 复制 [Blue Hour 目录](../marketplace/community.blue-hour)，改名为 `marketplace/community.my-look/`。编号以 `community.` 开头，后接小写字母，之后可用小写字母、数字和不连续的短横线，不能以短横线结尾。总长最多 72 个字符，确定后不要随版本改名。目录只放普通文件 `manifest.json`、`payload.json`，可另附不超过 64 KiB 的 `README.md`。JSON 用 UTF-8 无 BOM、LF 换行，末行也要换行。
2. 编辑 [payload.json](../marketplace/community.blue-hour/payload.json)。下面是一套双轨场景：

```json
{
  "profile": "look-v1",
  "content": {
    "version": 1,
    "name": "Blue Hour",
    "author": "VoidCast Community",
    "tags": ["ambient", "prism", "开场", "折射"],
    "bpm": 86,
    "layers": [6, 10, null, null]
  }
}
```

   换成自己的名称（1–64 字符）、作者（1–48 字符）、标签（最多八个，每个 1–24 字符），BPM 填 40 到 240 之间的数字。文字须可打印，首尾不留空格。`layers` 的四个位置固定对应原轨号 L1–L4，轨道排序不改变编号。每项填 `null` 或 0–11 的整数，至少放一个生成器。0 也是有效编号。不要加代码、路径、网址或自定义字段。

3. 对 **payload.json 的原始字节**计算摘要。下方用示例编号，制作时请换成自己的编号。新增条目还没写进索引时也能运行。

```sh
python examples/plugin/look_pack.py digest community.blue-hour
```

4. 把小写摘要填到[清单](../marketplace/community.blue-hour/manifest.json)和[市场索引](../marketplace/index.json)对应条目的 `sha256`。两处的目录编号、名称、作者、包版本、类型和许可证须一致。场景里的名称和作者也要匹配。包版本从 `1.0.0` 起。清单的 `schema_version` 与 `engine_api_min` 保持字符串 `"1"`，`kind` 为 `show-template`，`entry_point` 为 `payload.json`，两项权限都设为 `false`。
5. 索引按编号升序排列，每个编号只留一项。`profile` 填 `look-v1`，`min_studio` 填最低兼容客户端版本（不低于 `0.3.0`）。`preview.en` 和 `preview.zh-CN` 各写一条不超过 160 字符的排练建议，`source` 在 320 字符内说明来源与署名。索引格式版本为 `"1"`，最多 256 项，总大小不超过 1 MiB。按上面的命令检查、打包，再从 F7 打开，在工程副本里排练。

**封装格式**：市场包是未压缩的 ZIP32，根目录只有两份 JSON，各不超过 16 KiB。F7 本机读取器也接受 Deflate 压缩。整个包最多 2 MiB，清单最多 16 KiB，内容文件最多 1 MiB。按类型继续收紧：`show-template` 最多 128 KiB，只封装一个 `look-v1`、`rack-v1` 或 `gesture-v1`；`controller-map` 直接使用导出的非空 MIDI 映射，最多 64 KiB。其他类型请用 F7 导出。README 只留在源码目录。包内不放脚本、代码模块、着色器或媒体。

## 提交、审核与发布

- **作者**：用拉取请求（PR）提交源码目录和索引改动，不提交打好的包。注明改动、作者、再分发许可、所需轨数、实测客户端版本，以及画面有没有明显的亮度突变或快速运动。清理个人路径、凭据和私人演出信息。三套示例采用 `AGPL-3.0-or-later`，请参阅[项目许可证](../LICENSE)与[插件接口例外](../LICENSE-EXCEPTION-PLUGINS.md)的适用范围。
- **审核者**：核对源文件、署名与许可，跑检查，再用 F7 打开打好的包。核对两种语言的排练建议，验证放入空列、重复导入、移除，确认主画面和 BPM 没变。最低兼容版本要实际验证。SHA-256 能核对字节，不能证明作者身份。
- **维护者**：同一作品沿用编号。只要包文件有变化就提高版本：修正升补丁号，兼容新增升次版本，不兼容改动升主版本。对照上次发布的索引，单独复核移除项和最低版本变动。不要用同一版本号替换已发布的包。合并目录项不会自动更新客户端内置名单。

```sh
python examples/plugin/look_pack.py release dist
python examples/plugin/look_pack.py check --previous dist/index.json
```

`release` 需要新目录或空目录。它生成 `<id>-<version>.voidpkg`、`index.json` 和记录**整包及索引**摘要的 `SHA256SUMS`。保留本次索引，下次修改后用第二条命令与它对照，再发布到另一个目录。若要撤下有问题的版本，提交审核时一并移除目录与索引项，或用**更高版本号**重新发布上次可用的内容。告诉使用者应恢复哪一版；本机副本不会自动回退。
