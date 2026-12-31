# 维护 FX 目录

以 `crates/voidcast-studio/` 为基准目录。应用在构建时生成静态表；演出过程中不读取 JSON，也不加载本地覆盖文件。修改目录后需要重新构建，不需要迁移旧工程。

| 要改什么 | 改哪里 |
| --- | --- |
| 名称、分类、搜索别名、介绍、旋钮标签、垫子短名、预设名、样图标签 | `catalog/zh-CN/fx.json` 和 `catalog/en-US/fx.json` |
| 浏览顺序、分组、样图强度、鼓垫快捷菜单、默认值、预设内容 | `catalog/fx.json` |
| 参数显示算法、检索入口、生成表的使用方式 | `src/fx.rs` |
| 校验规则、生成器 | `catalog/fx_build.rs`，由 `build.rs` 调用 |
| 新的画面算法 | 原生渲染器及其处理流程；目录只描述已有实现 |

## 改一个已有效果

例如要让用户搜「推近」能找到画面缩放：在中文目录 `effects` 内找到 `"key": "frame_zoom"`，向 `aliases` 追加 `"推近"`。两种语言的名称、说明、分类、分组名称、参数、短名和别名都会进入同一份索引。多个搜索词取交集，忽略大小写。输入 `@Q` 可以按打击垫筛选，空格后继续输入搜索词。别名不用两种语言逐一对译。

要移动浏览位置，调整主目录的 `order`，不要改 `id`。特效库和鼓垫「更换效果 → 全部效果」共用 `groups` 的顺序，组内按 `order` 排列。第一组必须是 `all`，它只用于筛选；其他组必须至少有一个效果。`group` 决定所属分组，`accent` 仅控制色标，语言目录内的 `category` 是卡片和检查器使用的分类文字。每种语言的 `groups` 用 `name` 和 `hint` 表示分组名与提示，只有 `all` 的提示可留空。

### 调整悬停样图

特效卡片和助手的对照图共用一套样图。只想让预览中的变化更明显时，在主目录对应效果中写 `sample_value`。例如色散偏移用 `4` 作示范，实际添加到机架时仍从 `control.reset` 的 `2` 开始。省略 `sample_value` 时，样图沿用重置值。它必须满足旋钮范围和步进；频闪不生成效果样图，也不能指定该值。

样图文字在两份语言目录的 `sample` 对象里：`original` 是原图，`after` 是处理后的图，`manual_only` 标记手动效果。每个标签限中文 7 字、英文 12 字符。卡片停留一秒后展示静态对照，不会触发主画面。样图按 20:9 绘制；所有效果的原图和处理图共用 2.5 MiB 像素预算，编译时按效果数确定尺寸，最大为 160×72。

## 兼容约定

- `effects[].id` 是写进工程和控制映射的编号。从 0 连续递增，发布后只能追加，不可删除、重排编号或将旧编号给新效果。`renderer` 是原生 `FxKind` 成员名；图形界面构建时静态检查每个编号及 `RACK_CAPACITY`。内部色调映射不属于可编辑效果。
- `key` 是跨文件引用名，使用小写 ASCII 单词、数字和下划线，每段以字母开头。改显示名称不改 key。Rust 侧引用 `crate::fx::ids::FRAME_ZOOM` 等生成常量，避免再写裸编号。前五个演奏宏占用另一个编码空间的 0–4，不要把宏码直接当作 FX 编号。
- 三份文件的 `schema` 当前都是 1。各语言目录按 key 对齐，不依赖数组顺序。每个分组、效果和预设必须在两套文案中各出现一次。禁止重复 key、漏翻、额外条目、空白标签和多行文本。
- 效果文案中 `pad` 是普通打击垫标签，`inline` 为可选的窄版标签。没有后者时沿用前者。中文分别最多 3/2 个字符，英文 6/5 个字符。需要改英文长名时不必同步拉长垫子。

## 新增效果或预设

1. 先为新效果实现渲染逻辑，更新 `crates/voidcast-native/src/renderer/plan.rs` 的 `FxKind` 与相关分派，保留已有编号。核对着色器、机架容量及采样预览。只改 JSON 不会添加算法。
2. 主目录 `effects` 追加记录，设置 `id`、`key`、`renderer`、`group`、`accent`（0–3）、`opacity`（0–1）及 `control`，将 key 放入 `order` 一次。两种语言都添加对应效果记录。
3. 参数范围满足 `0 ≤ min ≤ reset ≤ max ≤ 4` 且 `min < max`。`scalar`、`degrees` 不带比例；`pixel` 和 `percent` 要给正数 `scale`；`beat` 取整数，`folds` 按 0.5 步进。后两种显示后缀来自语言目录的 `beat_suffix` 或 `folds_suffix`，保留必要的前导空格。
4. 新增出厂预设时，向主目录 `presets` 追加连续 `id`、稳定 `key` 和非空 `slots`，在两种语言的 `presets` 追加对应名称。每项使用 `effect` 引用效果 key，按机架顺序排列；同一效果只能出现一次，不允许预设额外引入频闪。`amount` 是旋钮原始值，`opacity` 在 0–1 内，固定参数用 `"modulation": "fixed"`、不设触发用 `"trigger": "off"`。其他枚举见生成器及 `Trigger`。
5. 在项目根目录运行检查。例如：

   ```sh
   cargo test -p voidcast-studio fx::tests
   cargo test -p voidcast-studio --features gpui-ui gpui_app::fx_browser
   cargo test -p voidcast-studio --features gpui-ui gpui_app::drum::controls
   cargo test -p voidcast-studio --features gpui-ui gpui_app::drum::menu
   ```

构建脚本会跟踪三份 JSON 和生成器本身，输出 `OUT_DIR/fx_catalog.rs`。不要手改或提交生成文件。若报缺失翻译，按语言和 key 递补；若原生编号断言失败，先对照 `FxKind` 和已发布工程编号，不要为消除报错调整旧编号。最后用旧工程、两个语言、窄版打击垫和一个预设各复核一次。

## 八个打击垫的出厂设置

要调整右键「更换效果」里的常用项，只改 `catalog/fx.json` 的 `drums.quick_effects`。按菜单顺序写 1–8 个效果 key，不能重复、引用不存在的效果或加入频闪。频闪只在「全部效果」中提供，并标明仅限手动。改菜单不会重设用户的鼓垫映射。

`catalog/fx.json` 的 `drums.pads` 使用独立于机架效果的编号。八个槽位对应工程、乐句和控制器的固定顺序。用 `key` 在两份语言目录的 `drums` 下查找显示名，修改名称不改 `id`、`key`、`letter`。改译文或调整 JSON 行的排列不会改变按键。中文最多 3 字，英文最多 6 字符。

- `letter` 是不重复的大写字母。B（黑场）、F（定格）、J（乐句台）和 M（MIDI 映射）是保留键，配置成鼓垫按键会阻止构建。键盘按下和松开、F1 键帽、打击垫、MIDI 学习和 `@Q` 检索共用 `DRUM_PADS`。两份 `desk.json` 的 `shortcuts_list` 都只在对应按键列写一次 `{drum_keys}`，构建时引用 `crate::fx::pads::LEGEND`；两组紧凑按键名使用 `pads::GROUPS`。
- 默认鼓垫的窄版名称取自两份语言目录的 `drums[].inline`，省略时用 `name`。窄版限中文 2 字、英文 4 字符。名称跟着鼓垫的 `key`，不跟着键盘字母。重新绑定到机架效果后，显示该效果的 `pad` 或 `inline`。
- `strength` 与 `tail` 是 0–200 的整数百分比；`rgb`、`zoom` 范围为 0–100。`velocity.normal` 和 `soft` 分别控制键盘或指针的普通击打与轻击，不替换 MIDI 力度。`tail_ms` 是短、中、长三档时长（毫秒）。这些数据仅定义出厂值，不覆盖个人映射。
- `impact` 保持在 0 号位，独立使用 RGB 和缩放，`voice` 必须为 `null`。其余槽位的 `voice.effect` 引用已有直接通道的效果 key。`full` 是满力度时的通道值，`ceiling` 限制加力度后的最大值。像素化使用像素，其余通道使用 0–1。乐句推荐读取 `pads::NATIVE`，自动打击按语义常量选垫子。
- 八垫是现有协议边界，不能只在 JSON 里加第九个。改动前检查键盘冲突、MIDI 通道 10 的 36–43 号音符、旧乐句和演出手感。运行 `cargo test -p voidcast-studio real_midi::drums` 与 `cargo test -p voidcast-studio i18n::desk_catalog`，并在编排模式测试按下、重复、抬起和失焦。

## 工作区文字与 FX 共用字段

`src/i18n.rs` 的 `Strings` 定义公开字段和数组长度。修改已有工作区文案时，编辑两份 `catalog/<locale>/desk.json` 中同名的 `strings` 项。新增字段时先声明 Rust 类型，再补两种语言的值。普通标签用字符串，列表用数组；`shortcuts_list` 每项为 `[按键, 说明]`，`browser_sources` 每项为 `[名称, 分类, 色标, 说明]`。两份的色标（0–3）与数组次序要对应。源数组下标是插入编号，旧版光球仅保留在 `shader_names_short`，不可加入可插入源。

`splash_title` 沿用按版本确定的 `APP_NAME`；`browser_effects` 与兼容字段 `fx_chroma_grade`、`fx_rgb_shift`、`fx_vignette`、`fx_stage_bloom` 直接取 FX 目录，不用在 `desk.json` 中重复填写。

`catalog/desk_build.rs` 在构建时检查重复键、语言键集、非空文字、数组长度、元组格式、色标和占位符。占位符如 `{count}`、`{0}` 和 `{}` 在对应位置的两份文案中名称和次数必须相同，允许换序；双花括号不计作占位符。此校验不执行变量替换。生成的 `OUT_DIR/desk_catalog.rs` 是两个 `Strings` 常量，Rust 同时检查遗漏或多余字段、类型及数组长度。运行 `cargo test -p voidcast-studio i18n::` 可检查目录及旧版兼容行为。
