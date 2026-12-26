# 用 MCP 让 AI 操控正在跑的 nbs-rs

这一页只讲接线和口径，不讲实现。目标是一件事：**编辑器窗口开着 + IDE 里填好一条 MCP 配置，AI 就能动这个窗口里的工程**。

## 1. 准备两个可执行文件

```bash
cargo build --release -p nbs-app -p nbs-mcp
```

出来的是 `target/release/nbs-rust.exe`（编辑器）和 `target/release/nbs-mcp.exe`（桥接）。
桥接是个薄壳：它在 MCP 那一侧讲 stdio，在编辑器那一侧连本机回环端口，自己不存任何工程数据。
Windows 上让所有 Agent 共用一份独立的运行副本。直接启动 Cargo 的输出文件时，
即使没有工具调用，常驻的 stdio 进程也可能让下一次构建报“拒绝访问 (os error 5)”。
编译完成后双击仓库根目录的 `update-mcp.bat`，把仓库内 `.mcp-bin/nbs-mcp.exe` 的绝对路径填入各客户端。
脚本按修改时间选择 `target/debug` 和 `target/release` 中较新的 `nbs-mcp.exe`，时间相同优先 Release。
以后升级时再次双击即可。内容相同会跳过更新，否则脚本会强制停止所有使用本仓库运行副本的进程，
中断正在执行的调用。请等任务结束后再更新，必要时在客户端重新连接 MCP。
旧配置仍占用构建目录时，可先用 `cargo build --release -p nbs-app` 单独构建编辑器。

## 2. IDE 里填 MCP 配置

```json
{
  "mcpServers": {
    "nbs-rs": {
      "command": "D:/develop/RustProject/note-block-studio-rs/.mcp-bin/nbs-mcp.exe"
    }
  }
}
```

不需要 `args`：桥接默认去编辑器的配置目录读发现文件（见第 4 节）。
`--client-name` 可选，填了会出现在编辑器「外部控制」窗口的连接名单里，方便认出是哪客户端连的。

## 3. 编辑器那一侧要先答应（默认不答应）

外部控制**默认关**。三种开法，优先级是命令行 > 环境变量 > 设置页：

| 开法 | 怎么做 | 能开到什么程度 |
| --- | --- | --- |
| 设置页 | 窗口里勾「启用外部控制（打开窗口就监听）」 | 监听 +（单独一条勾）危险动作 + 读写目录 |
| 环境变量 | `NBS_RUST_CONTROL=1` | 只有监听。它能开通路，**永远**给不出危险动作 |
| 命令行 | `nbs-rust.exe 歌.nbs --control` | 监听；`--control=端口` 指定端口；`--control-dir=<目录>` 可重复地加读写目录；`--control-danger` 放危险动作 |

想临时按住不改设置页，用 `NBS_RUST_CONTROL=0` 起一次就行。
关掉要在窗口里取消勾选——只把 IDE 配置删掉不算关，端口还在听。

危险动作是四类：退出程序、用浏览器打开链接、替你回答界面确认框、清空「最近打开」。
默认全挡，界面会说「危险动作仍被挡」。没想清楚就别勾——那一条勾等于允许 AI 替你按「退出」。

## 4. 桥接怎么找到窗口

编辑器答应之后，会在配置目录写一份 `control.json`：端口、令牌、协议版本、pid、应用名。
桥接读它，然后连 `127.0.0.1:<端口>`。目录规则两边共用同一份实现：

1. `NBS_RUST_CONFIG_DIR` 指哪儿算哪儿；
2. Windows：`%APPDATA%\nbs-rust`；
3. Linux：`$XDG_CONFIG_HOME/nbs-rust`，再退 `$HOME/.config/nbs-rust`；
4. 都没认出来时兜底 `./.nbs-rust`。

**能不能连上，取决于谁能读这份文件里的令牌**——同机能读到 `control.json` 的进程就能连。
这就是全部的访问控制，服务只绑 `127.0.0.1`，不监听外网网卡，并发连接上限 8。
别把配置目录放进共享盘或同步盘。

连不上只有三种原因，报错会说是哪一种：编辑器没起、编辑器没答应（没写发现文件）、目录算错。
第三种用 `--config-dir <目录>` 顶掉，或者干脆 `--port <端口> --token <令牌>` 直连（令牌就在这份文件里）。

### 这一答到底是哪个编辑器说的

同机开着好几个窗口、或发现文件是上一个实例留下的时候，「连错人」比「连不上」更难看出来——
回执照样 `ok`，只是答的不是心里那个工程。身份有两格，各管一半：

- **认文件**看 `get_snapshot` 的 `path`：那是完整路径，另存之后跟着变，还没存过的工程是 `null`；
- **认进程**看 `pid`——`ping` 的 `pong` 和 `snapshot` 都带，值是**答话那一个编辑器**的进程号，不是桥接自己的。

`server_info` 把「桥接以为」和「谁真的答了」并排摆出来：

```json
{"instance": {"source": "discovery", "port": 54321, "editor_pid": 18296, "discovery_pid": 18296,
              "same": true, "started_unix": 1760000000, "app": "nbs-rust"}}
```

- `source`：`discovery` = 端口是从发现文件读的；`direct` = `--port/--token` 直连，没有文件可翻；
  `none` = 那份目录里翻不到发现文件（这一问也就没连上，`ok` 必是 false）。
- `same`：`editor_pid == discovery_pid`。`false` 就是说这个端口后面坐的**不是**文件里记的那个进程——
  这一答的 `path` 别信，先让人确认是哪个窗口。任一边缺值时是 `null`，那是「没法判」，不是「对不上」。
- 令牌不在这一格里，也不会出现在任何回执里。

两个容易当成身份、其实不是的东西：`song_session` 只在整首替换（新建 / 载入 / 导入）时推进，**另存成别的文件不动它**；
`open_window` 是程序窗里面摊开的面板或模态窗（`SongInfo`、`settings`…），关掉就是 `null`，跟「哪个工程的哪个窗口」无关。
旧版编辑器不回 `pid`，读进来是 `0`，意思是「对面没说」，不是进程号 0。

## 5. 不开 IDE 也能问一句：一次性命令行

桥接除了当 stdio 服务，还能一条一条直接调，脚本不用写握手：

```bash
nbs-mcp --call get_snapshot
nbs-mcp --call get_notes '{"tick_from":0,"tick_to":31}' --json
nbs-mcp --call get_notes '{"view":"runs","limit":200}' --json
nbs-mcp --call clear_song '{"discard_changes":true}'
nbs-mcp --call set_notes '{"cells":[{"tick":0,"layer":0,"instrument":0,"key":"C4"}]}'
```

参数几百个格子时别塞进命令行——shell 引号比调用本身更容易出错，用 `--call-file` 换来源，路径给 `-` 读标准输入：

```bash
nbs-mcp --call set_notes --call-file cells.json
nbs-mcp --call set_notes --call-file - < cells.json
```

文件里是空的（或只有空白）等于没给参数；读不到文件、JSON 坏掉都在连编辑器之前退出（码 2），报错会点名是哪一份来源。

默认打一行状态：

```
set_notes ok rev=6 cells_changed=1 layers_changed=0 meta_changed=false dirty=true data=file "…"
```

要看整份回执 JSON 就加 `--json`。退出码分得开，是因为该改的东西不一样：

- `0` 编辑器答成；
- `1` 编辑器答不（闸门、参数、当前状态），原因在 `error.code`；
- `2` 没连上或命令本身不对——该动的是启动方式或参数拼法，不是工程。

核对「AI 会看到什么口径」不需要编辑器在场：

```bash
nbs-mcp --names                        # 47 条工具名
nbs-mcp --dump-tools set_notes         # 只看一条：说明 + 入参 schema
nbs-mcp --dump-tools set_notes --json  # 同一条的机器可读版
```

`--dump-tools <工具>` 就是失败回执里那句「形状看 `--dump-tools …`」指的写法；名字打错会直接说「工具面里没有这条」，不会打一份空表装作成功。

## 6. 结果怎么读

MCP 那一侧的 `isError`：**两层里任何一层答「不」，`isError` 都是 true**——桥接没碰到编辑器（`transport` 有值），或编辑器答了不（`outcome.ok == false`）。
失败时也把整份回执原样放进 `structuredContent`，所以读完 `error.code` 再决定下一步，别接着往下写。

`error.code` 是对外契约，字符串不会随便换：
`bad_argument` / `not_found` / `locked_layer` / `rev_conflict` / `tab_gone` / `parked_tab_readonly` / `requires_active_tab` / `expect_required` / `needs_confirm` / `modal_open` / `window_open` / `busy` / `unsupported` / `not_allowed` / `io` / `out_of_range` / `timeout` / `closed` / `internal`。

每条写操作的回执都带 `report`：`rev`、`cells_changed`、`layers_changed`、`meta_changed`、`dirty`、`history_len`。
`cells_changed` 可能小于你给的条数——写下去和原来一样的格子不算改动。
图层这一面按「谁改的谁回声」给数据：`layer_update` 只回 `data.layer`（`kind:"layer"`，被改的那一层），
是哪一层写在 `report.message` 里；整张表只在 `get_layers`，层多时给它 `layer_from / layer_to`
（层号闭区间，越界或反向回 `out_of_range`，回的是哪一段写在 message 里）。省略两头才是全表——
整张表的字节随层数走，八十层的工程一次读回相当于一大批没人逐行看的数字。

`open_file` / `import_midi` 是整首替换，撤销历史一起清空，算不出差量，所以这两条的 `cells_changed` / `layers_changed` 是**新工程的规模**（几个音符、几层）；`song_session` 同时加一，用它判断「工程被换过」比看数字更直接。

落点的规则分两侧说清楚（2026-12-13 起）：

- **界面侧**：载入新歌（打开 .nbs、MIDI 导入窗点「导入」、导入 schematic、欢迎窗打开、启动参数）优先填进
  「没动过的空白标签」——空白 = 没有音符 + 没落过盘 + 撤销栈一条不剩，台前那一格优先，其余按标签条顺序取第一个；
  没有这种空白才另开一格。开机那一格就是这种空白，所以「打开一个文件」不再让标签条变长。
- **外部控制侧**本来就不新开标签：`open_file` / `import_midi` 是整首替换**当前那一格**（或 `tab` 点名那一格），
  `tabs` 数量前后不变，脏的话要先 `discard_changes=true`。刚开机那一格正好是空白，所以第一次调用填的就是它。

两侧都一样：要长期引用某一格，用 `list_tabs` 回给你的 `id`，别拿「调用前后各查一次标签数」推断它开了新工程。

### 读音符的额度（`get_notes`）

一次 `get_notes` 默认最多回 **1000 格**、约 **128 KiB**，两个额度谁先掐住算谁，回执 message 会说这一趟是被
`limit` 还是 `max_bytes` 定的。要更多就点名：`limit` 硬上限 20000，`max_bytes` 硬上限 1 MiB——给得比硬上限大不报错，
会被压回上限并在 message 里明说压回了，所以「我要全部」不会变成「那就都给我」。
截断时 `data.truncated` 是 true，**`total` 始终是区间内真实条数**（不是回给你的条数），所以「还差多少」看得境况，别把截断当整首。
回给你的顺序是 tick 升序、同 tick 按层升序，截断切在中间，所以续读请用**把区间切小**（按 tick 段或按层段）的方式分段问，别拿最后一条的 tick 当下一起点——那一 tick 上层号更大的格子会被跳过。

三种形态按用途选，`view` 省略就是 `cells`：

- `cells`：逐格数组（`tick/layer/instrument/key/velocity/panning/pitch`），要精确改哪一格时用；也是唯一会给**小节文字视图**（`bar_overview`）的形态，`bars` / `ticks_per_bar` 只在它上面出文字，别的形态里这两个参数只用来定区间。
- `columns`：同一批数据拆成 8 根等长数组（`tick/layer/instrument/key/velocity/panning/pitch/out_of_range`），逐格等价、按数组对齐读，折算每格字节约是 `cells` 的三成，适合整段过一遍；条数额度跟 `cells` 同一个。
- `runs`：按段汇总（层、乐器、音高、起止 tick、格数、力度起止）——**同层同乐器同音高且 tick 连续就并成一段**，力度记成起止两个数，所以一条渐音是一段而不是十几段。摸谱面结构用它最省，上限管的是段数（`total_runs` / `total_cells` 给全量的段数和格数，`truncated` 只说明段被切过）。

字节额度是按形态估的（`cells` 每条约 112 字节、`columns` 折算每格约 33、`runs` 每段约 128），估的是 JSON 字节的量级，
真实大小随数值位数上下浮动，所以额度是「这一趟别撑爆上下文」的闸门，不是精确配额。想先摸底就 `get_snapshot`
（`total_blocks` / `song_length` / `layer_count`）或 `get_notes` 的 `runs`，别一上来读整首。

### 分页读取和跳转历史

`get_history(offset=0, limit=50)` 按编辑器菜单顺序从新到旧返回记录，包括已撤销且可以重做的操作。默认取 50 条，最多 100 条。只要原有摘要时传 `limit=0`。偏移超出范围会得到空列表。

- `offset` 表示从最新记录开始跳过几条。将 `next_offset` 原样用于下一页，直到它为 `null`。跨页核对 `report.song_session` 和 `report.rev`，改变后重新读取。
- `entries` 每条包含操作名 `label`、已执行标记 `applied`、当前位置标记 `current` 和操作后的步号 `target`。记录按 1 至 `len` 编号，`cursor=0` 时没有当前条目。栈最多保留 512 步，旧记录淘汰后步号会移动。
- 调用 `jump_history(target=12, expect_rev=87)` 回到执行完第 12 步的状态。实际使用时从记录取 `target`，从同一份回执取 `report.rev`，并使用相同的 `tab`。传 0 回到最早保留状态，传 `len` 重做到最新状态。越界返回 `bad_argument`，版本不匹配返回 `rev_conflict`。
- 跳转保留重做分支，之后产生新的编辑才会丢弃该分支。前台跳转会停止播放，后台跳转沿用后台写入开关和版本检查。跳转、撤销和重做的回执只带历史摘要。

## 7. 闸门：不带就等于不认错

这几个开关默认全是「不」，因为「AI 猜你想要覆盖」和「你想要覆盖」是两件事：

- `overwrite`（`save_as` / `export`）：目标是别人的文件时必须为 true；
- `discard_changes`（`clear_song` / `open_file` / `import_midi` / `exit`）：有未保存改动时必须为 true，这些动作连撤销历史一起丢；
- `expect_rev`（写操作）：填上一次回执里的 `rev`，对不上就 `rev_conflict` 而不是覆盖掉别人刚改的。当前标签省略 = 不校验；后台标签写必填，缺了回 `expect_required`；
- 读写目录：路径必须落在编辑器放行的目录里（设置页那栏 + `--control-dir`）；
- 有模态框挂着时写操作回 `modal_open`（只读操作不受影响）。

### 标签寻址（协议 v2）

- 请求信封新增可选 `tab`。`{"id":稳定会话号}` 或 `{"index":标签条位置}` 二选一；两个都给或都不给回 `bad_argument`。省略 `tab` 的旧调用仍打当前标签。
- `id` 只在标签关闭时失效，重排不影响；`index` 从 0 起算，重排后会指向别的标签。长期持有引用用 `id`，关闭后的引用回 `tab_gone`，不要当 `rev_conflict` 重试。
- `list_tabs` 返回每首的 `id/index/title/filename/dirty/rev/total_blocks/song_length/layer_count` 与 `active_tab`；`switch_tab` 切标签并停播；`close_tab` 关闭指定标签。`title` 与标签条、窗口标题同源（2026-12-23 起）：文件名主干优先（不带后缀），没落盘退回歌内名字，两样都空写「新文件」（优先级 2026-12-25 翻过一次）；带后缀的完整路径看 `filename`。
- `get_snapshot/get_notes/get_layers/get_selection/get_history/get_instruments` 接受 `tab`。读后台标签不切歌、不重算音频或特效；后台快照的 `playhead/playing/modal_count` 为 `null`，`active_tab` 与 `tabs` 仍描述真实标签条。
- 后台**文档级写默认关闭**。设置页「允许修改后台标签」开启后，`set_notes/remove_cells/batch_field/transpose/select/place_selection/layer_*/set_meta/undo/redo/jump_history` 可带 `tab + expect_rev` 执行；历史与撤销仍走各标签自己的 `Document`，不动当前标签的音频/特效缓存。
- 播放、seek、文件、导入导出、任务和 `run_action` 等全局/交互操作打后台标签回 `requires_active_tab`，任何档位都不放开。
- `close_tab` 遇到脏标签且没带 `discard:true` 时回 `needs_confirm`，不会挂一个无人回答的弹窗；明确丢弃才关闭。
- `run_action("answer_modal", {"answer":"yes"|"no"|"cancel"})` 支持三态；旧的 `{"yes":true/false}` 仍兼容。它仍受危险动作开关约束。

## 8. 写音符的口径

- `tick` / `layer` 都从 0 起算，和 `.nbs` 文件一致；
- `key` 是 0..=87 的键号，**也收音名**：`45` 与 `"F#4"` 等价，`"C4"`、`"Bb4"`、`"F♯3"` 都认。等音异名（`"Cb4"`、`"B#3"`）和不写八度（`"C"`）会被拒而不是被猜——它们在键盘上没有唯一位置；
- Minecraft 原生只播 33..=57。`get_instruments` 的回执里带 `mc_key_range`，就是编辑器判 `out_of_range` 用的同一对数；超出范围的音符会照写，但会标出来，导出后是静音音符盒；
- `instrument` 先问 `get_instruments` 再写：内置 0..=19，自定义从 20 起，随手写个不存在的号会得到 `out_of_range`；
- `velocity` 省略取 100，`panning` 省略取 100（中央），`pitch`（音分）省略取 0；
- 一次 `set_notes` = 一次撤销，整批先校验后落笔，要么全成要么全不动。

### 按范围删（`remove_cells`）

摘格子有两种说法，**二选一**：逐格点名 `cells`，或给一个 `scope` 让服务端自己去挑里面已有的音符。两份同时给是 `bad_argument`——到底听哪份不清楚。

```bash
nbs-mcp --call remove_cells '{"cells":[{"tick":4,"layer":1}]}'
nbs-mcp --call remove_cells '{"scope":{"scope":"rect","tick_from":0,"layer_from":0,"tick_to":31,"layer_to":3},"filter":{"velocity_max":20}}'
nbs-mcp --call remove_cells '{"scope":{"scope":"all"},"filter":{"outside_mc_range":true}}'
```

`scope` 的形状和 `batch_field` / `transpose` 用的完全一样（`{"scope":"all"}` 或 `{"scope":"rect", 四个边界}`，`to` 必须不小于 `from`）。这里只认 `all` / `rect`：`selection` 会当场拒——浮动选区里的音符**已经离开网格**了，那是「摘出来待放回去」的一批，放回去用 `place_selection`（或 `select target=none`），不是删网格上的格子。

`filter` 只在给了 `scope` 时有意义（配逐格 `cells` 同样会被拒，因为逐格点名的东西没有可筛的余地）。字段是 `instrument` / `key_from` / `key_to` / `velocity_min` / `velocity_max` / `outside_mc_range`，省略的那条不设限，**都成立才算命中**（与，不是或）。`outside_mc_range: true` 是唯一一条两方向的：键号低于 33 **或** 高于 57 都算——这正是导出前最常清的那批静音音符盒，用 `key_from` / `key_to` 那种单段区间表达不了（`false` 会被拒，那是「不设限」的另一种写法，请省掉）。

回执把三个数分开报，因为它们是三件事：

```
remove_cells ok ... "ticks 0..=31 x layers 0..=3 (filter velocity 0..=20): 5 matched, 4 removed, skipped 1 notes on locked layers"
```

- `matched` = 范围里符合条件的格子，含锁定层上那些**没敢动**的；
- `removed` = 真从网格上下来的，`report.cells_changed` 就是它；
- 锁定层那一份只报数、不动手，要清就先 `layer_update` 解锁。

一格都没命中时**不开事务**：`rev` 不推进、撤销表多不出空条目，回执会说「范围内扫了几格、没有一格符合条件」。条件里的数会先验一遍——不存在的音色（`out_of_range`）、上下界反了、力度写得比模型上限还大（`>100`），都当场拒掉，不会退化成一句「命中 0 格」让笔误看起来像「这段本来就没东西」。命中数超过一次调用的 50000 格上限同样要分批（`bad_argument`，会说给了多少）。

### 按段铺包络（`batch_field` 的 `mode=run`）

`mode=set / add` 说的是「一个数」，`mode=run` 说的是「一条线」：给一张档位表，段里第 1、2、3… 格
分别取 `values[0] / values[1] / values[2]`，一次调用铺完整条渐强／渐弱线，不用把坐标抄成几百个 `cells`。

```bash
nbs-mcp --call batch_field '{"field":"velocity","mode":"run","values":[20,40,60,80,100],"scope":{"scope":"rect","tick_from":0,"layer_from":0,"tick_to":31,"layer_to":1}}'
```

- **段就是 `get_notes` 的 `view=runs` 说的那一段**（同层、同乐器、同音高、tick 连续）。先问一遍
  `{"view":"runs"}` 再照那个形状写，读到的和写进去的是同一批格子——两边共用一份切段代码，
  不会各算各的；
- **每换一段重新从表头起**，比表长的段沿用最后一档；回执会说清「几格是靠复用填的」，
  免得人以为表被谁截断了；
- **隔 tick 的音各成一段**，所以那种「稀疏的线」只会吃到第一档。这不是漏格子，是按段铺的口径本身；
  要一条连续的线，先把它填密，或者逐格点名改用 `set_notes`；
- `run` 只认 `scope=all / rect`：浮动选区里的音符已经离开网格，没有「段内第几格」可数；
- `value` 与 `values` 二选一——`run` 只吃 `values`，`set / add` 只吃 `value`。两份同时给、
  或该给的那一份没给，都在动网格之前拒掉，不留「铺到一半」的工程；
- 锁定层照旧**跳过**并单独报数。范围、段数、铺开落在哪一段 tick 都复述在回执里，
  因为「第几格取了哪一档」这件事没有范围就没法校验。

音名↔键号那张表是**从 A 起**的（`A0=0`、`B0=1`、`C1=2`…，八度号跟着 NBS 惯例走），别按「C0=0」心算：
按 C 起算会把 sol/la/si 那一档整体低半音，而写进去和读回来用的是同一张表，所以两头都对得上、只有耳朵能发现。
要确认某张表就 `get_instruments`（带 `mc_key_range`）或直接问一句 `nbs-mcp --dump-tools set_notes`。

## 9. 播放与网格的口径

- **一格（tick）多长** = `1 / tempo` 秒：`tempo` 是「每秒走几格」，tempo 10 时 1 秒走 10 格，不是 1 秒 1 格；
- **`tempo` 不是 BPM**：BPM = `tempo × 15`。`get_snapshot` 两个字段都给（`tempo` 和 `bpm`，后者就是界面那行的数），
  想按 BPM 定速度就 `set_meta {"tempo": BPM / 15}`，写完回读 `bpm` 确认；
- **小节**：每节 `time_signature × 4` 格（默认拍号 4 → 16 格一小节），这就是界面竖线的间距。
  拍号在读写时夹在 2..=8，所以 12/8 那类文件进来会落到 8 → 32 格一节；
  按小节读旋律就 `nbs-mcp --call get_notes '{"bars":[0,3]}' --json`，
  回执的 `data.bar_overview` 每节一行 `tick:音名(音色)`（音名由状态栏同一张表生成，不用自己把键号心算回去）；
  想换宽度加 `ticks_per_bar`（可与 `bars` 同给），一次最多 256 节，`bars` 与 `tick_from` / `tick_to` 互斥；
  这份文字视图只长在 `view=cells`（默认那档）上——`columns` / `runs` 里这两个参数只用来定区间，回执会说一句；
- **`play` 的落点**：从当前播放头起播；播放头已经到或越过曲尾时先归零，回执说一句「已归零」。
  需要显式起点就先 `seek` 再 `play`；
- `pause` 留住播放头，`stop` 把播放头送回 0，`seek` 的 tick 可以是小数（落在两格之间）；
- `set_loop` 只改循环开关，别的元数据不动。

## 10. 导入 MIDI：先预演，再落歌

`inspect_midi` 和 `import_midi` 吃同一套参数，区别只在要不要换掉当前工程：

```bash
nbs-mcp --call inspect_midi '{"path":"D:/songs/jazz.mid"}' --json
nbs-mcp --call import_midi '{"path":"D:/songs/jazz.mid","discard_changes":true}'
```

预检跑的是真的导入算法，算完就丢，`rev` 一点不动。它回的核对单和导入回执同一个形状：音符数、层数、层名、`length_ticks`、tempo 与 BPM、超 MC 音域的个数、按映射判成静音的个数，逐通道 / 逐鼓音 / 逐声部的计划，加上这次**真正生效**的选项全表。先预演再落歌，是给「我以为这份文件长这样」找一个可以对的地方。

- 省略选项 = 复刻人坐在导入窗前看到的那份，不是出厂默认值：通道与鼓映射按 GM 表现算，标量取自偏好。出厂那份的鼓表是空的，照它导会把打击乐整段判成静音。
- 选项里的字段名**拼错会被当场拒**（这几份结构体不认未知字段）。「写错」和「省略」在结果上是两件事：省略该走基线，写错不该悄悄变成基线。
- `channels` 不含通道 9，9 的映射写在 `drums`，`note` 要用预检给你的那些音号；`instrument: -1` 是「这条通道不要」，不是「用 0 号音色」。
- `enhanced` 是窗上那套延音 / 拆声部 / 去重 / 越界配器。只给子字段却不给 `enabled: true` 会被拒——你以为在调延音，实际走的是传统路径，那才是最难查的一种没生效。越界替换表 `substitutes` 只覆盖内置 0..=19，给一行就整行替换出厂那一行。
- `remember: true` 是这条链上唯一会动用户长期设置的开关：把这次的映射写回 GM 表并存进偏好，等于替人点了窗上那个「记住」。省略就是 false，想改一次而不留痕就别给。
- `precision` 收 0 / 1 / 3 / 7，对应窗上 1 / 2 / 4 / 8 倍；它同时决定 tick 密度，同一份文件 8 倍比 1 倍长四倍。

### 延音那一族（`sustain` / `sustain_tracks` / `sustain_density`）

延音 = 把一条长音按该乐器的**实测余音**重敲成多颗，而不是每 tick 铺一块。窗上是三档单选，这条面也照三档给：

```bash
nbs-mcp --call inspect_midi '{"path":"D:/songs/strings.mid","enhanced":{"enabled":true,"sustain":"tracks","sustain_tracks":[0]}}' --json
```

- `sustain` 收 `"off"` / `"all"` / `"tracks"`；**老写法 `true` / `false` 仍然认**（等于 `all` / `off`），但回执里只会出字符串那一种——一份回声同时认两种写法，调用方每次都得先判类型。
- `tracks` = 只重敲 `sustain_tracks` 列出的轨。白名单存的是 **MIDI 轨下标**，和预检回执 `tracks[].index` 同一套编号；`sustain_candidates` 是界面那一页按时值筛出的候选（同一个函数算的），照着填就行。候选只是提示：不在里面的轨号仍是合法输入，只是那轨音短，大概敲不出第二下。
- 四种「写了等于没写」的组合当场拒：`sustain = tracks` 而白名单是空的（一颗都不会重敲）、白名单给了但 `sustain` 不是 `tracks`（整份被跳过）、轨号超出这个文件的轨数、以及延音一族（`sustain_tracks` / `sustain_fade` / `sustain_density`）任何一项配 `sustain = off`。理由和拼错字段名同一类：结果看着正常，实际什么都没变。
- `sustain_density` 是重敲排多密：`measured`（省略时的默认，也就是老行为）按实测余音换算间隔，`every_tick` 每 tick 一块（和 Miau 的步长对齐）。**它改变的是落在哪些 tick**，预检的 `notes`、导入后的 `get_notes` 都数得出差别；只有当换算出的间隔本来就是 1 格时两档才相同。
- 白名单会排序去重后回显（`[1,0,1]` 回来是 `[0,1]`）——它是个集合，不是顺序有意的列表。
- 这一切都以 `applied_enhanced` 的回声为准：预演一次、照着导一次，两份回声应当逐字段相同，不同就是该修的 bug。


## 11. 音频转 MIDI：许可、环境，和一条必须点名的交付路径

四条件对应转录窗上的四个按钮，全部**立即回任务句柄**（python 子进程动辄几十秒到几十分钟，
不让一次调用憋着，也不让一条请求挂住界面线程），之后 `job_status` 轮询、`job_cancel` 能停：

| 工具 | 要许可 | 要装好的环境 | 干什么 |
| --- | --- | --- | --- |
| `transcribe_probe` | 否 | 否 | 问 Python / torch / MuScriptor 版本和 GPU 情况，不下载任何东西 |
| `transcribe_prepare_env` | 是 | 否 | uv 建 venv、装 MuScriptor 与 torch（几百 MB） |
| `transcribe_prepare_model` | 是 | 是 | 只取权重并加载一遍，先验显存与精度，不识别音频 |
| `transcribe_audio` | 是 | 是 | 音频 → MIDI，`result` 带产物与核对数 |

**许可那一下只能人自己勾。** MuScriptor 权重是 CC BY-NC 4.0、环境要现装几百 MB，所以
「确认本地下载和模型使用许可」这个勾只认人在「音频转 MIDI」窗口里点的那一下：
AI 面没有代勾的入口，`options` 里也没有这个字段，`list_actions` 的逃生舱里同样没有它。
没勾时三条得到的是 `not_allowed`，那句话会点名该谁去勾——**这不是接线故障，别绕**。

`options` 省略哪个字段就用窗口里当前那一份（和 MIDI 导入同一个口径），字段名拼错当场拒。
取值域在这儿就钉死了：`model` 是 `small`/`medium`/`large`，`device` 是 `auto`/`cpu`/`cuda`，
`dtype` 是 `auto`/`float32`/`float16`，`beam_size` 是 `1..=4` 的整数，`temperature` `0..=2`，
`cfg_coef` `0..=3`，`model_path` 要本地 `.safetensors`（给空串是显式清掉窗上那行）。
错在起子进程之前，是为了三十秒后回来的不是「任务失败」而是一句能照着改的话。

**要接着导入就必须给 `save_midi`。** 转录产物本来落在编辑器自己的
`<workspace>/.work/transcription/jobs/…`，那个目录**不在**路径白名单里，
`import_midi` 读不到它——这是刻意的：白名单是这台机器上唯一的门禁，不该因为
「文件是我自己生成的」就放行。给一个落在放行目录里的 `.mid` 路径，
覆盖别人的文件照样要 `overwrite=true`，之后接现成的那条链：

```bash
nbs-mcp --call transcribe_probe
nbs-mcp --call job_status '{"id":1}'
# 人在窗口里勾过许可之后：
nbs-mcp --call transcribe_prepare_env '{"cuda":false}'
nbs-mcp --call transcribe_audio '{"audio":"D:/in/take.wav","save_midi":"D:/out/take.mid","overwrite":true}'
nbs-mcp --call job_status '{"id":3}' --json
nbs-mcp --call inspect_midi '{"path":"D:/out/take.mid"}' --json
nbs-mcp --call import_midi '{"path":"D:/out/take.mid","discard_changes":true}'
```

转录任务的 `result` 除了 `raw_note_count`（模型报的原始音符数），还带回窗上那两条核对：
`preview_notes`（预览读到的音符）、`importer_events`（NBS 导入器读到的事件数）、
`note_count_mismatch`（两者不一致）。对不上时**窗口里那个「导入」按钮会直接停止**，
这里照实报而不替人决定——真正会落进歌里的数量看下一步 `inspect_midi`，
它按你准备用的那套选项算，且 `import_midi` 会拒掉算不平的结果。

一次只跑一个转录任务：这四条共用同一份 venv 和权重缓存，并发跑出来的失败形状很难看。
窗口里已经有一个在跑、或任务表里已经排着一个，都会得到 `busy`。

## 12. 这套面做不到的事

- **没有截屏**，也没有任何「看一眼界面」的能力。想知道现状就调 `get_snapshot` / `get_notes` / `get_diagnostics`，它们是这件事的替代；
- 必须靠鼠标拖动的流程没有等价物，会回 `unsupported`；能列出有哪些动作的，是 `list_actions` + `run_action` 那对逃生舱；
- schematic / datapack 导出没接进工具面（`export` 只到 wav / midi / png）；
- 转录窗上的 SoundFont A/B 试听没接进来：要听识别出来的效果，用 `export`（wav 是离线渲染，不需要那个几百 MB 的音色库勾）；
- 撤销栈有容量上限，`get_history` 会告诉你游标和长度；
- 它操作的是**正在跑的那个窗口**，不是磁盘上的文件：想让 AI 改完再存，要显式 `save`。

## 13. 连接会闲下来：断了之后桥接怎么处理

事实先摆出来（`nbs-control/src/server.rs` 与 `client.rs`，不是推测）：

- 服务端每条连接的读超时是 `request_timeout × 2`，默认 **60s**；空闲满 60s，那条连接的线程就自己退出了，服务端也不登记在册了。
- 桥接等一条回执的上限是 **45s**（故意小于服务端的 60s 总闸，让主线程先说完「我排到了吗」）。
- `--call` 每次调用都新建一条连接，所以它**看不见**这个现象——只有常驻的 MCP 会话（IDE 里那条 stdio）会长时间空闲。

症状就一句话：**开局几条全成，放着不动一阵子之后每条都失败，而且重启 IDE 之前不会自己好。**

现在桥接的处理口径（`nbs-mcp/src/lib.rs` 的 `dispatch_link`）：

1. 任何传输层失败——连不上、对端断了、等回执超时——**一律作废这条连接**，连同 socket 一起丢掉。
   不能「放弃这一答、接着用这条」：我们不等了，服务端还在往这条连接上写那一答。
   留着它，下一问先读到的是上一问那张过期回执（旧 `rev`、旧计数），看着像答对了其实答的是过去的事；
   更坏的一版是那一答压根没来，于是每问都慢到等满 45s。
2. 下一问从新握手开始重连。
3. **只有「重发不会多出副作用」那一类会自动重发一次**。这一份名单是 `Op::is_resend_safe()`：
   只读的那 13 条（`ping`、`list_actions`、`get_snapshot`、`get_notes`、`get_layers`、`get_selection`、
   `get_instruments`、`get_diagnostics`、`get_history`、`list_tabs`、`job_status`、`job_list`、`inspect_midi`）
   **外加 `seek` 和 `stop`**——它们碰走带，但落的是绝对位置、或本来就该停着，重发一次和发一次一样。
   重发之后拿到的是新连接上现算的答案，`rev` 也是那时的；桥接会往 stderr 写一行「断过一次」，日志里翻得到。
4. **写操作和起播绝不自动重发**：请求可能已经落进主线程的收件箱了，重发一遍就是改两回。
   `play` 也在这条里（它同样可能已经落过一次：重发是把人正听着的播放从头冲一遍，而「响过几次」回执里看不见），
   `pause` / `set_loop` 一起留在名单外——桥接不知道服务端此刻的走带状态，要不要重来该由调用方判断。
   这种失败回的是 `transport`，文案会点名「没有替你重发」，并让你先 `get_history` 读 `undo_label`：
   这一笔真生效的话它就是撤销列表第一条的 label（`set_notes` 那批写的 label，没写则是默认那句），
   紧接着的 `rev` 也该比上一次回执大；落盘那一类直接看产物文件在不在。两个都对不上才是「没落下来」，那时重放才安全。
   连接照样重建好了，下一问站在新的那条上。

`server_info` 现在当场敲一次 `ping` 再答，分两格：`bridge` 那格是桥接自己（不用编辑器在场也答得出），
`editor` 那格是问出来的「现在接不接得住」，`parked_write` 是最近一次握手公布的标签能力。接不住时整条走 `transport`，所以 MCP 侧 `isError=true`、
`--call server_info` 的退出码是 **2**（没连上）而不是 0——「面板 ready」不等于「编辑器接得住」。

另外：IDE 比编辑器先启动也不会把服务顶死了。旧做法开局连不上就 `exit(2)`，客户端只看见「MCP 服务起不来」，
窗口后来开好了也没用，得重启 IDE；现在服务照样起来、工具面照样全在，第一问再连。

**故意没做的两件事**：把 60s 空闲超时取消，以及加一条保活心跳（每 30s 发一个空行）。
心跳能续命，但服务端的取消闸只在解析出一条真请求之后才检查，而 `stop()` 手里没有连接登记表——
只发心跳的客户端会在人取消勾选「启用外部控制」之后继续占住一条线程和一个客户端名额（上限 8）。
这和「关掉必须是立刻关掉」那条口径冲突，要做得连着登记表和闸一起做，不是一个空行能收口的。
长导出这类重活本来就走 `job_status` 轮询，不会把一条连接按在主线程上 45s 以上，所以这里不需要为它放宽上限。

## 14. 排查顺序

1. `nbs-mcp --call ping` —— 一句就知道通不通；想知道「桥接活着但编辑器接不住」是哪一格，读 `server_info` 的 `editor`；
2. 不通先确认编辑器答应了吗：设置页那栏会写「正在监听 127.0.0.1:<端口>」和发现文件全路径；
3. 路径对不上就 `--config-dir`，或者从 `control.json` 里取端口和令牌走 `--port` / `--token`；
4. 连上了但一条都调不动：看 `error.code`，`modal_open` / `window_open` 是界面挡着，`not_allowed` 是闸门没开；
5. 失败的是 `transport` 而不是 `error.code`：那是桥接这一层没送到，跟参数无关，别去改 JSON。
   「放着不动一段时间之后全失败」就是这一类，见 §13——读操作和 `seek` / `stop` 桥接自己会重连重发，
   写操作与 `play` 不重发，要你先拿 `get_history` 的 `undo_label` 确认这一笔落没落，再决定要不要重放；
6. IDE 侧看不到工具：确认 `command` 指向的是 `nbs-mcp`，不是 `nbs-rust`；
7. 「参数少写了一个字段，回执却成功」这条路已经堵上：MCP 每条工具的顶层入参都声明
   `additionalProperties: false`，多给或拼错的字段名当场拒，报错里点名是哪个字段、合法的是哪些。
   `--call` 那一行还会替你补上工具名和 `--dump-tools <工具>`。
   管的只是**顶层入参**：`tab` / `options` / `meta` 这些来自线协议、嵌在 `$defs` 里的结构照各自的默认值走，
   那套形状要留给协议前后兼容，不适合收紧。

日志和给人说的话一律走 stderr，stdout 只放协议字节和脚本要的产物——所以「IDE 里配置没生效，直接跑一下看看」这件事在 `--call` 上是能做的。

## 15. 编译时 `failed to remove file nbs-mcp.exe`

症状：`cargo build --release` 到最后一个 crate 报

```
error: failed to remove file `D:\develop\...\target\release\nbs-mcp.exe`
Caused by: 拒绝访问。 (os error 5)
```

而且同一次构建里 `nbs-rust.exe` 已经换掉了——只有这一个删不动。

**这不是调用失败，是文件占用**：Windows 上正在跑的 exe 镜像不让删也不让覆盖，cargo 只能先删后写。
持锁的是那条**还在跑的 `nbs-mcp.exe` 进程**，它的父进程是 IDE 的会话 worker，不是 nbs-rs 编辑器。

两件事因此管不着它：

- 编辑器里取消勾选「启用外部控制」——那停的是**编辑器进程内**的 TCP 服务端，桥接是另一个进程；
- 关掉编辑器窗口——桥接退出只看 stdin 有没有被客户端关掉（`serve` 在等 `waiting()`），编辑器在不在它不管。

IDE 里把这条 MCP 服务关掉通常会杀掉进程；但**配置开关不保证回收已经派生出来的那一条**，
所以残留的桥接会一直占着，直到那个会话或 worker 退出。

先认出是哪条（它的命令行就是被锁的那份路径）：

```
tasklist | findstr /i nbs-mcp
wmic process where "name='nbs-mcp.exe'" get ProcessId,ParentProcessId,CreationDate,CommandLine /format:list
```

按打扰从小到大三条路：

1. `taskkill /PID <那条> /F`。桥接不存任何状态，回执都是当场问编辑器要的；IDE 里重新启用会拉一条新的。
2. 把 IDE 的 MCP `command` 指到 `target` 目录**之外**的一份副本（发布后拷过去），
   以后 cargo 怎么写 `target/release` 都不会和它抢同一个镜像。
3. 开发期换输出目录：`cargo build --release --target-dir target-dev`。

这是 §13 那轮口径带来的代价，不是缺陷：那一轮特意让「开局连不上也照样把服务起来」，
就是为了不再逼你重启 IDE；常驻就意味着一直占着自己那份 exe。
以前 IDE 比编辑器先启动时它会 `exit(2)`，反倒不占锁——同一件事换了两面。
