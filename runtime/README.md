# Legato Runtime 0.21.0

[0.21](../docs/product/v0.21.md) 沿用结构 18。实时文字和最近一次工具调用见 [接入说明](../docs/architecture/live.md)。`auto` 的 `compose` 操作将文字交给用户选定的执行者，只读拟定。`proposal` 通过返回的 turn 读取候选设置，保存仍经过对应模块的授权与校验。普通比较可通过 `round` 的 `invite` 动作把勾选的材料交给新实例只读回答。CLI 的 `decisions` 仍列出所有未结束的组，客户端收件箱只计需要处理的组。


[0.20](../docs/product/v0.20.md) 延续 0.19.0 的结构 18。项目持续审查默认值只影响后续工作，旧授权受规则版本约束。交付检查摘要随原轮次读取，不重新执行命令。

[任务与交付](../docs/product/v0.19.md)使用结构 18。0.18.x 升级前会保留 `before-v019-*.sqlite3`。0.17.x 升级前会保留 `before-v018-*.sqlite3`。升级前先等当前任务结束，停止旧 Runtime 并退出旧客户端。从 0.16.1 首次打开时会备份 `before-v017-*.sqlite3`。不要同时运行两个版本。

## 本次深度与项目规范

在关联了项目的会话里，先查询项目规范，再明确指定实际实施者。以下示例使用临时会话 1。发送会入队，后台运行会调用真实执行者并可能消耗额度。检查命令需要独立授权。

~~~sh
legato-runtime mission '{"action":"profile","session":1}'
legato-runtime send 1 claude '检查空输入行为' --access read --policy '{"depth":"deliver","checks":[{"line":"python3 -m unittest -v","title":"空输入返回 False","case":"test_empty"}],"background":true}'
legato-runtime mission '{"action":"list","session":1}'
~~~

depth 可选 chat、execute、deliver。仅 deliver 会加载主项目的规范。显式提供的字段优先，checks 整组覆盖。保存规范用 saveProfile，传入查询返回的 root、saved.rev 对应的 rev、lead 和 policy。规范不包含权限授予。

恢复前调用 previewRecovery，传 session、id 和 rev。核对本次快照后调用 recover，沿用这三个字段，传入返回的 basis 并显式设置 confirm 为 true。可附加 instruction、lead、checks 和预算。文件或标准变化后重新预览。人工核对无测试的成果使用 signDelivery，必须写明 note。见 [本机验收脚本](tests/delivery_cli.py)。

## 本次调度

以下示例中的数字是临时会话及运行编号。先用 list 查看最新的 id、session 和 rev，每次操作都要使用对应的版本。CLI 独立运行时，显式选择 background 才允许在没有桌面心跳时新增派发。send 只入队，启动 serve 或 once 会实际调用执行者。

```sh
legato-runtime send 1 claude '请检查登录兼容性，找另一位执行者独立审查' --access read --policy '{"mode":"suggest","continuous":true,"allowed":["claude","codex"],"independent":true,"access":"read","rounds":4,"minutes":15,"calls":3,"fixes":0,"background":true}'
legato-runtime mission '{"action":"list","session":1}'
legato-runtime mission '{"action":"clarify","session":1,"id":1,"rev":4,"text":"会带上哪些测试结果？"}'
legato-runtime mission '{"action":"approve","session":1,"id":1,"rev":8,"target":"codex"}'
legato-runtime mission '{"action":"record","session":1,"scope":"project","topic":"包管理器","body":"使用 pnpm"}'
```

- 传入 `--policy` 时明确指定主执行者，不可同时使用自动路由或计划模式。省略本轮权限时采用只读，省略策略权限时沿用本轮权限。开启持续推进时两处权限必须一致。
- 受控队列项带有 mission 编号。不要通过队列编辑、并行或转换工作流来修改受控步骤。委派的 shared 列出会共享的决定，确认时使用刚核对过的 rev。原文或范围变动后应先重新读取运行记录。
- mode 可选 manual、suggest、auto。允许的主执行者与接收者为 codex 和 claude。continuous 单独控制持续推进。调用预算按送达执行者的轮次预留，项目检查只占用轮数。path 限定可申请修改的相对目录，command 只能指定支持的检查。权限与脚本版本仍单独核验。
- 工作流使用 flow 的 run 操作，额外传入 lead 和同一份 policy。执行期间的图版本固定，可另存下一版。pause、resume、stop 作用于已有运行。extend 接受新的绝对上限。变更授权、目标或文件后，请重新检查，旧批准不可复用。
- legato_delegate 仅提出咨询或审查。legato_progress 只报告下一步、完成或阻塞。legato_decision 校验用户原文与范围，推断项需确认。确认、拒绝、替代、撤销分别使用 confirm、reject、edit、withdraw 和对应的决定 id。

## 会话任务与原文查询

示例使用临时会话 1。任务号来自 `current` 或 `items[].id`，普通对话的编号为 0。写操作可携带 `goal` 和 `epoch` 防止覆盖已变化的归属。拆分与合并保留原轮次、工作流与派发回执。

```sh
legato-runtime goal '{"action":"list","session":1}'
legato-runtime goal '{"action":"create","session":1,"title":"登录兼容","turns":[1]}'
legato-runtime goal '{"action":"resolve","session":1,"text":"只修第二条","exclude":[]}'
legato-runtime goal '{"action":"switch","session":1,"target":0}'
```

`split` 需要选中的 `turns` 或 `flows`，`link` 把选中记录归入 `target`，`merge` 将当前任务合入 `target`。`dismiss` 忽略指定 `turn` 的任务建议。`revoke` 从当前任务正在执行的历史查询中移除指定材料。下一次使用对应的原生线程时会重建上下文。

主输入框发送时可用 `issueRef` 传入选中的意见对象或同一批次的对象数组。每个对象携带 `id`、`batch` 和 `rev`，手动勾选时带 `snapshot: true`。任一对象过期或归属不符会回滚整次派发。关联修复与操作授权单独检查。普通讨论保留处理状态。并行结果的采纳回执含来源 `goal`，输入框的插话和追问也带当前任务号。

Codex 和 Claude Code 的公开主会话可调用 `legato_history`。参数 `kind` 为 `search`、`message`、`decisions`、`changes`、`reviews`、`tests` 或 `workflow`。`query` 为字面文本，`id` 为返回的来源标识，不使用时传空串。每次最多返回 20 项。搜索命中可能是片段，按 `id` 读取可用原文，用 `excerpt` 和返回状态区分。`suggest` 仅在本地登记一个任务标题建议，用户主动采纳才建立任务。

运行时按实际执行中的轮次确定会话、项目集合、任务和排除项，拒绝使用工具参数切换作用域。工作流子进程、并行候选和私有审查进程不暴露此工具。完整检索内容不写入工具事件，事件保存操作类型、状态及来源标识。检索无权触发命令、重用旧审批或修改文件。排除和撤权不能收回之前已发给服务的内容。

## 修改、审查与验收

数据库结构 17。从 0.15.0 首次升级会保存 `before-v0151-*.sqlite3`。从结构 13 首次升级会在数据目录保存 `before-v015-*.sqlite3`，完整步骤见 [macOS 使用说明](../docs/macos.md)。先等待旧任务结束并停止旧 Runtime。下面使用示例项目会话 1 的第 1 轮。

```sh
legato-runtime changes '{"session":1,"turn":1,"action":"index","scope":"turn"}'
legato-runtime outcome '{"session":1,"turn":1,"action":"view"}'
legato-runtime outcome '{"session":1,"turn":1,"action":"add","revision":0,"title":"旧客户端仍能登录"}'
legato-runtime outcome '{"session":1,"turn":1,"action":"summary"}'
```

- `changes` 的 index 仅返回索引。file、seen、mark、note 使用对应行的 turn、written 和 path。mark 另带 part 的 key、布尔 value 和当前 token。撤销使用 restore、keys 和最新 token。单文件预览要带 only 指定同一路径。移动要包含 linked 中的全部 key。
- `outcome` 的 turn 锚定任务起点。view 返回 doc、items、jobs、checks、profile。更新需提交 doc.rev 作为 revision，冲突时先重读。history 可回看规则和决定。profile 以 profile.rev 单独校验，保存不会触发推理或修改项目持续审查授权。
- extract、review、retry、merge、discuss、fix 会创建真实推理任务，可能消耗额度。review 传入 profile，retry 用 job 指定缺席的轮次，merge 用 batch 指定整组。fix 和 discuss 使用 issues 中稳定的意见 ID 及目标 harness。前者按询问权限派发，后者只读。check 使用 item 与 command 申请本机命令。sign 记录人工依据。命令行只入队，执行使用 serve 或 once。界面会请求启动 Runtime。
- `summary` 的 `active` 统计全部进行中的任务。查看审查、命令验证和标准提取的进度分别读取 `reviewActive`、`verifying` 和 `extracting`。活动和收件箱中的 `outcome`、`task` 分别对应操作和来源轮次。
- 核对时保留受管文本版本。命令成功记录范围限于用户明确关联的检查。评审意见有原始输出，无法解析时保留原文供核对。

在仓库根目录使用已构建的本机 Runtime 复测。下列 Python 测试均使用临时数据库。最后一项在只允许回环网络的 macOS 沙箱内调用本机 Codex 与 Claude Code，模型回复由本地测试服务提供。

```sh
cargo test --locked --manifest-path runtime/Cargo.toml
python3 runtime/tests/outcome_checks.py "$LEGATO_RUNTIME" --cargo
python3 runtime/tests/outcome_ui.py "$LEGATO_RUNTIME"
python3 runtime/tests/outcome_inbox.py "$LEGATO_RUNTIME"
python3 runtime/tests/local_cli.py "$LEGATO_RUNTIME" --outcomes
```


可选的升级对照测试需要另备 0.14.1 的可执行文件。在临时目录验证待发顺序、清单、接管策略、数据库备份和完整性，再对 1,000 轮历史、300 份文件修改做三次采样。新建的两份审查仅排队，无需登录。

```sh
python3 runtime/tests/outcome_upgrade.py "$LEGATO_0141_RUNTIME" "$LEGATO_RUNTIME"
```

## 会话队列与接管

旧命令 `release <会话ID>` 仅兼容非预排队列。发现暂停的预排项会拒绝整批恢复。先用 `show` 重新查看，核对目标与实际顺序，再用 `continuity` 的 one 或 all 携带当前 token 提交。不要在脚本里遇到拒绝后无条件改用 all。

[macOS 升级步骤](../docs/macos.md)同时适用于独立 Runtime。以下命令假设已有会话 1、清单为空，执行时请替换会话 ID 与当前版本。

```sh
legato-runtime send 1 claude "核对登录接口" --stage
legato-runtime send 1 codex "审查兼容性" --stage
legato-runtime continuity '{"session":1,"action":"add","revision":0,"title":"兼容旧客户端"}'
legato-runtime show 1
```

- `--stage` 保存为暂停项。与 `--queue` 不同，它需要用户确认才执行。命令行的 `continuity` 只提交本地变更，执行消息还需要 `serve` 或 `once`。
- `show` 返回 `queue.entries`、`queue.token`、`tasks.rev` 与 `policy.rev`。核对后将最新的 token 与待处理轮次 ID 传入 `legato-runtime continuity '{"session":1,"turn":2,"token":"替换为实际值","action":"before"}'`。队列支持 before、after、edit、pause、cancel、one、all、side 和 convert。修改后重新读取，过期请求会被拒绝。
- `continuity '{"session":1,"turn":2,"action":"inspect"}'` 读取中断证据。确认后才可用 resume，参数包括原 turn、target、evidence（inspect 返回的 token）、confirmed、note 与 readOnly。dismiss 仅结束这项请求。策略 manual、suggest、auto 各自按会话保存，auto 还需要明确的 allow。
- 清单使用 revision 防止覆盖。原生计划和 `legato_tasks` 更新保留来源。手动勾选不写入命令回执。history 可查最近 40 个清单快照。

## 复测 0.14

在 macOS 的仓库根目录运行。将 `LEGATO_RUNTIME` 设为构建出的可执行文件绝对路径。CLI 回归使用本机 Codex、Claude CLI、Node 和隔离的回环服务，窗口用例使用 Native Shell。可将 `LEGATO_TEST_SHOTS` 设为已创建的截图目录。

```sh
cargo test --locked --manifest-path runtime/Cargo.toml
python3 runtime/tests/local_cli.py "$LEGATO_RUNTIME" --handoff
python3 runtime/tests/local_cli.py "$LEGATO_RUNTIME" --long-handoff
python3 runtime/tests/local_cli.py "$LEGATO_RUNTIME" --lost-exit
python3 runtime/tests/queue_ui.py "$LEGATO_RUNTIME"
python3 runtime/tests/local_cli.py "$LEGATO_RUNTIME" --desktop --rescue-ui
python3 runtime/tests/history_ui.py "$LEGATO_RUNTIME" 500
python3 runtime/tests/history_ui.py "$LEGATO_RUNTIME" 1000
```

## 草稿与附件

本地图片随草稿保存或在入队事务内提交。`send --image` 在选项校验或入队失败时不会留下未引用的图片。移除图片会在保存草稿时核对同一工作空间的其他引用。旧版无引用的图片在打开工作空间且记录已满一小时后回收。详见[图片回收规则](../docs/product/v0.12.md#0122-图片回收)。

日常会话支持 `send <会话ID> codex|claude <消息> --image <本机图片路径>`，可重复指定图片。`steer <会话ID> <任务ID> <文字>` 只提交补充请求。通过 `show <会话ID>` 核对 guidance 状态，失去回执时不重放。详见[输入、权限和迁移说明](../docs/product/v0.12.md)。

Rust 进程拥有 SQLite 日志、任务和原生绑定。[macOS 窗口](../docs/macos.md) 和终端共用同一份本地数据库。支持同一条主会话在 Codex 与 Claude Code 间切换、排队、查看已完成原文和从另一个终端答题。

## 引用、派发与持续审查

`cite` 与 `review` 读取 JSON 对象。编号只在当前空间有效。下例假设会话 1 已有完成的回答，会话 2 是目标。请以实际生成的引用编号替换示例中的 7。

```sh
./legato-runtime cite '{"action":"pin","source":{"kind":"session","session":1}}'
./legato-runtime cite '{"action":"preview","id":7,"live":true}'
./legato-runtime send 2 codex '核对最新要求' --refs '[{"id":7,"live":true}]'
./legato-runtime review '{"action":"list","session":2}'
```

- `pin` 的来源可为 `session`、`file`、`diff`、`node`、`answer` 或 `result`。文件需 `root` 和相对 `path`，Diff 用事件 ID，节点用工作流 ID、`run` 和 `node`，回答与候选用轮次 ID。省略 `live` 时固定选取时的原文。
- `review` 的 `policy` 读取指定 `root` 的设置，`save` 提交原版本号及编辑后的 `policy`。`developer` 与 `reviewer` 选择执行者，`limit` 为 1 到 10，`command` 为空时跳过测试。`approveCheck` 和 `autoFix` 分别控制检查命令和已自动写入文件的授权。
- `review` 的 `list` 展示所属会话记录及当前空间待决定的审查。`stop` 与 `continue` 传 `id`、`revision`，后者可带 `note`。继续后重新核对磁盘内容、复核，最多再修复一轮。标准工具审批仍经 `inbox` 与 `answer`。
- 在 runtime 目录使用 `python3 tests/local_cli.py ./legato-runtime --review` 运行本地模拟模型与实际 CLI 的测试，使用 `python3 tests/review_ui.py ./legato-runtime` 验证 macOS 窗口。执行前请先构建对应版本的 Runtime，也可将命令中的可执行文件路径换成构建结果。

## 工作空间与检查点

桌面窗口记住上次选择的空间。CLI 及已启动的后台服务始终绑定自己的 `--home`。原数据目录对应默认空间。其他空间使用原目录内 `spaces/<id>`。切换桌面视图不修改已启动服务的目录。独立测试时用临时的 `LEGATO_HOME`。`desk` 接收 JSON 字符串或通过 `-` 读取标准输入。

```sh
./legato-runtime desk '{"action":"info","session":1}'
./legato-runtime desk '{"action":"search","query":"兼容"}'
./legato-runtime desk '{"action":"checkpoint","session":1,"name":"接口定稿"}'
./legato-runtime desk '{"action":"preview","session":1,"point":1}'
```

- `createSpace`、`renameSpace` 传 `name`。`switch` 传空间 `id`。`share` 传已确认的个人记忆 `memory`、`rev` 和目标空间 `spaces`。空列表撤销额外共享。
- `link`、`primary`、`unlink` 传 `session` 与绝对路径 `path`。多项目节点使用 `project`，可选 `references` 目录列表与 `outputs` 直接前序编号列表。
- `branch` 传 `session`、消息序号 `seq` 与 `kind`，分别用 `dialog`、`work` 或 `history`。历史分支另传 `point`，省略 `seq` 时以检查点为准。`restore` 必须传原 `session`、`point` 和核对过的完整变更项数组 `changes`。冲突、伪造或过期的项会被拒绝。
- `python3 tests/desk_cli.py ./legato-runtime` 走查 macOS 窗口。`python3 tests/local_cli.py ./legato-runtime --continuity` 使用隔离目录及回环测试服务演练三项目审批和恢复。见[验收与限制](../docs/product/v0.8.md)。

## 执行者与扩展

`hub` 接收 JSON 或 `-` 读取标准输入。管理操作只修改指定 `LEGATO_HOME` 的 SQLite 数据。输出可能包含本机路径、已分配技能和启动参数。分享前检查内容，参数里不要填写凭证。

```sh
./legato-runtime hub '{"action":"list"}'
./legato-runtime hub '{"action":"settings","cwd":""}'
./legato-runtime hub '{"action":"recommend","text":"审查刚才的改动","access":"read"}'
```

- `add` 接收 `title`、可执行文件绝对路径 `path` 和字符串数组 `args`。`probe` 与 `remove` 使用返回的 `id`。检查连接会启动对应程序。`send` 的执行者可以是 `auto`、内置 ID 或通过检查的自定义 ID。`--profile` 可指定与执行者匹配的配置名。
- `preview` 传 `change` 和可选的项目 `cwd`。`change.op` 可用 `skill`、`mcp`、`profile`、`rule`、`routing` 或 `undo`。核对结果后，`apply` 用相同范围、相同变更和完整 `preview`。有同名冲突时需 `confirm`，启用备用时另需 `allowFallback`。
- `recommend` 只跑本地规则。`classify` 将任务正文和可用候选交给指定工具，需运行服务或 `once`。`classified` 用 `turn` 查询结果。实际派发与分类分别计费，取决于所选工具。
- macOS 离线测试可运行 `python3 tests/hub_cli.py ./legato-runtime`。追加 `--desktop` 需要 Native Shell。协议双向测试使用临时目录和本地模拟执行者。见[验收范围](../docs/product/v0.7.md)。

## 自动化

在 runtime 目录运行。以下示例创建一条未启用的只读规则，随后查看规则列表。`save` 会返回 `id` 和 `rev`，请用返回值替换示例中的编号。仅保存草稿不会调用模型。

```sh
./legato-runtime auto '{"action":"save","enabled":false,"spec":{"name":"每日审查","harness":"codex","trigger":"daily","time":"09:00","access":"read","cwd":"/absolute/path/to/project","prompt":"核对改动并跟进遗留问题","memory":"检查旧版兼容性","carry":true}}'
./legato-runtime auto '{"action":"list"}'
./legato-runtime auto '{"action":"history","id":1}'
```

- `auto -` 从标准输入读取 JSON。`run` 显式派发一次，`resume` 启用，`pause` 暂停，`revoke` 取消预授权，`undoMemory` 撤销最近一次规则记忆修改。传入用户核对过的 `id` 与当前 `rev`。`detail` 按 `session` 查看执行快照。`pauseAll`、`resumeAll` 对所有规则生效。执行依赖正在运行的 `serve`。拟定、运行和可选记忆提取均可能消耗模型额度。
- `trigger` 支持 `manual`、`daily`、`weekly`、`interval`、`git`、`files`。星期从周日 0 算起，时间采用本机 24 小时制。间隔按分钟计。`policy` 可填 `merge`、`each`、`skip`。指定相对监听目录可用 `watch`。Git 默认附哈希和变更统计，设置 `includePatch: true` 可以额外附上该次提交的有限补丁，可能包含已删除的源码。
- `access` 可填 `read`、`ask`、`scope`。预授权的 `dirs` 为已存在的项目相对目录，`commands` 必须为受控命令的精确文本。自动检查限制联网和项目写入，仍有本机读取能力。请仅对可信目录和脚本授权。`syncMemory` 允许执行者另发一次请求提取项目记忆。详见 [0.6 使用与边界](../docs/product/v0.6.md)。
- 本机离线集成验收可运行 `python3 tests/local_cli.py ./legato-runtime --automation` 和 `python3 tests/local_cli.py ./legato-runtime --desktop --auto-ui`。使用隔离临时目录、真实 CLI 和本地模拟响应，后者需要 macOS 图形会话、Native Shell 和完整源码依赖。`python3 tests/macos_startup.py /path/to/Legato.app` 在临时 HOME 下核对登录配置、文件触发、重启和恢复人工节点，无需调用模型。

## 记忆与输入核对

下例使用主会话 1。请用实际的会话、记忆和轮次编号替换示例。调用 `memory`、`receipt` 查看数据不会触发推理。

```sh
./legato-runtime memory '{"action":"add","session":1,"scope":"project","body":"保留旧客户端兼容性"}'
./legato-runtime memory '{"action":"list","session":1}'
./legato-runtime memory '{"action":"edit","session":1,"id":1,"rev":1,"body":"保留 v1 客户端兼容性"}'
./legato-runtime memory '{"action":"undo","session":1,"id":1,"rev":2}'
./legato-runtime receipt 1
```

- `scope` 支持 `user`、`project`、`instruction` 和 `session`。也可传项目绝对路径 `cwd` 管理项目。`approve`、`edit`、`remove`、`undo` 都要传当前 `rev`。`undo` 回退上一次变更，移除后可恢复。推断的个人偏好在确认前不注入任何会话。
- `memory '{"action":"extract","session":1,"turn":1,"harness":"codex"}'` 排队提取该轮用户文字。`policy` 带 `session` 和 `harness` 控制项目自动提取，空字符串关闭。提取需要运行服务且可能消耗所选执行者的额度。结果在 `list` 的 `jobs`、`entries` 中。
- `send` 支持 `--exclude m:1,t:2,w:3`，分别指记忆、对话轮次和工作流回传记录。`receipt` 中的 `sent` 为追加内容，`prompt` 为当前请求，`resumed` 表示是否计划延续旧线程。查看 `state` 确认执行状态。
- `cargo test --locked` 运行本地测试。`python3 tests/local_cli.py ./legato-runtime --desktop --memory-ui` 使用真实 macOS 测试窗口和隔离模拟服务。`--workflow` 核对竞争、融合、合入和后续主会话输入。

## 工作流命令

以下命令在 `runtime` 目录运行。先启动 `./legato-runtime serve`，在另一个终端使用已有主会话 ID。拟图会调用选定的本机 Harness。`flows 0` 可单独读取全局人工请求、运行列表和模板。

```sh
./legato-runtime flow '{"action":"plan","session":1,"harness":"codex","text":"让 #Codex 检查文档，然后 #Claude Code 只读审查结论"}'
./legato-runtime flows 1
```

也可以直接提交手写图。以下示例仅保存，无需模型调用。将命令返回的 `session`、`flow` 和最新 `rev` 一并传给 `run`。若服务未启动，运行请求会保存在本机，启动服务后调度。

```sh
./legato-runtime flow '{"action":"save","session":1,"base":0,"graph":{"title":"交付复核","nodes":[{"id":"confirm","title":"交付确认","kind":"human","deps":[],"prompt":"是否交给 Codex 检查？"},{"id":"review","title":"检查","kind":"read","harness":"codex","deps":["confirm"],"condition":"yes","prompt":"只读核对兼容性风险。"}]}}'
```

- `flow -` 从标准输入读取 JSON。`validate` 校验结构和执行入口，`save` 与 `plan` 使用 `base` 指定已有版本数，`template` 使用 `version`。草稿的基线过旧会拒绝写入。图定义和校验见 [graph.rs](src/workflow/graph.rs)。
- `pause`、`resume`、`stop`、`retry`、`restart`、`preview`、`apply`、`consult`、`reply` 带上 `session`、`flow`、`run` 和最新 `rev`。步骤操作还需 `node`。`apply` 逐项比对上次 `preview` 返回的完整预览对象。若状态有变，重新预览。人工决定用 `pass` 布尔值和可选 `text`。追问用 `harness` 与 `text`。
- `inbox` 和 `answer` 处理工具提问与审批，`decisions` 和 `decide` 处理候选，`flows` 返回人工节点。`flow_log` 记录事件，`flow_jobs` 将执行任务映射回图和节点。见 [调度器](src/workflow/schedule.rs) 和 [本机写入队列](src/workflow/writes.rs)。
- 升级前停止旧服务。从 0.11 迁移会生成 `before-v012-*.sqlite3`，升级至 SQLite 用户版本 11。备份包含原始明文数据。

## 在这台 Mac 上试用

本机项目的 runtime 目录已放入 macOS arm64 可执行文件和本地 SDK 依赖。从压缩包恢复或在别的设备开发，请先完成下面的源码构建。以下命令均在 runtime 目录运行。

```sh
./legato-runtime doctor
./legato-runtime serve
```

在另一个终端也进入 runtime，创建会话。用返回的 session 数字替换示例中的 1。

```sh
./legato-runtime new "兼容性审查"
./legato-runtime chat 1 claude
```

在对话中逐行输入。切换命令只改变下一条消息的目标，发送后才会访问所选工具。退出 chat 不会停止独立服务。

```text
记住两条约束。必须兼容 v1，空数组不能报错。请提出一个实现方案。
/codex
逐条审查刚才的方案，给出两项改进建议。
/claude
只解释第二项，指出它对应哪条约束。
/history
/exit
```

- `/plan` 选择 Codex 的计划模式，可触发结构化提问。用 `/codex` 或 `/claude` 改选。`chat` 一次只收一行，多行输入可从标准输入交给 `send`。
- `doctor` 只定位程序和 SDK 文件，不检查用户账号。使用真实服务前请先在执行机通过官方工具完成适用的登录。真实消息和允许转交的历史会交给所选 Harness，可能使用网络及账户额度。
- `new "名称" "/绝对路径"` 可以绑定已有项目。省略目录会创建独立空目录。Claude 保留用户级登录设置，使用 SDK 原生文件工具及 MCP。Codex 在完全访问时启用工作区沙箱下的原生工具，支持情况取决于所用接口与文件回执，普通项目命令通过 App Server 动态工具交给 Rust。尚未审核所有原生扩展、外部工具和沙箱组合，请先用不含私密资料的独立目录。不要据此授权无人值守写操作。

## 项目工具与审批

0.13 的 macOS 入口提供只读、询问与单次完全访问三档。CLI 为旧脚本保留 `auto`。普通项目使用 `legato_run` 或带项目相对子目录的 `legato_exec`。子进程直接接收参数。Git 写操作仍走 `legato_git`。

- `answer 5 本次会话允许` 或 `answer 5 此项目始终允许` 只适用于提供该选项的命令问题。`批准` 兼容旧版单次决定。
- `grants '{"session":1}'` 查看授权。加上 `"revoke":7` 撤销返回列表中的对应编号。
- `changes '{"session":1,"turn":2}'` 查看代码块、冲突和命令证据。确认后使用 `changes '{"session":1,"turn":2,"action":"restore","token":"预览返回值","keys":["src/main.rs:0"]}'`。预览过期须重新确认。原回复和其他路径保持可读。
- 从客户端撤销并重答时，把预览的 `token` 和全部 `keys` 放在同一次 `send` 的 `edit.restore` 里，使用 `kind: "dialog"`。运行时在同一数据库事务中创建对话版本、校验历史附件、复核文件并提交。不要分两次调用恢复与派发。独立撤销可选择部分代码块，但 `linked` 列出的同一次移动需要一起提交。
- 通过 `python3 tests/local_cli.py ./target/release/legato-runtime --engineering` 在隔离环境验证 SDK 原生文件调用、命令授权复用与撤销、权限降级、实时输出及中断回执。使用同一脚本的 `--desktop --command-ui` 测试收件箱与授权管理。

使用 `models codex` 或 `models claude` 查看可选模型。`send` 支持 `--model ID`、`--effort 档位` 和 `--access read|ask|auto|full`。省略权限按只读处理。`chat` 也保持只读。`--plan` 不能同时请求修改权限。`auto` 会直接编辑，`full` 允许本轮直接使用全部已支持的命令，详情见[权限范围](../docs/macos.md)。

`send 1 claude "修复空值处理" --access ask` 在已绑定项目的第 1 个会话中请求修复。运行 `serve` 时可从另一个终端使用 `inbox`，确认路径与预览后执行 `answer 5 批准` 或 `answer 5 '{"decision":"拒绝","feedback":"请保留旧接口"}'`。将示例编号替换为实际请求编号。`show` 的 `activity` 保留操作与结果。已经发生的工具效果在轮次失败时也会作为带来源的历史材料保留，避免切换后重复改动。

## 外部工具授权

交互式 Codex 会话可以处理 MCP 确认及扁平表单。项目权限和外部授权分开判断。执行 `inbox` 后核对服务来源、请求说明、字段和本地编号。以编号 5 为例，以下操作只选一项。

| 操作 | 命令 |
|---|---|
| 拒绝 | `answer 5 '{"action":"decline","content":null}'` |
| 取消该项请求 | `answer 5 '{"action":"cancel","content":null}'` |
| 允许空对象确认 | `answer 5 '{"action":"accept","content":{}}'` |
| 提交表单 | `answer 5 '{"action":"accept","content":{"count":0,"enabled":false}}'` |

表单字段以当前请求为准。多个入口只接受首次有效提交。非阻塞提问可在另一终端用 `answer` 回答。用 `events` 或 `show` 查看 `interaction` 事件，分别核实决定、原生回执和实际工具结果。授权不会成为普通问答历史。非敏感表单内容在回传前暂存于本机明文库，切勿输入凭证。停止或断线后旧请求不能重发。

## 代码交付

主项目会话向兼容的 Harness 注册 `legato_git` 工具。`status`、`diff`、`log` 可以直接读取。操作参数 `paths` 是换行分隔的相对路径。`commit` 仅提交指定路径。`stage`、`commit`、`branch` 与 `worktree` 在窗口的「Git → 权限」里按项目预授权。`push`、`force`、`delete` 和 `amend` 均需单项批准。`full` 不会取消这些 Git 审批。计划、自动化和隔离候选不会获得此写入工具。

数据库自 v10 起保存各工作空间内的项目授权、提交关联、远端元数据及发送指纹。令牌存于桌面进程的内存。内嵌 PTY 生命周期跟随应用，退出后不会重放命令。详见 [0.10 使用范围](../docs/product/v0.10.md)。

本地验证在项目根目录运行 `cargo test --locked --manifest-path runtime/Cargo.toml`。macOS 构建后可运行 `python3 runtime/tests/local_cli.py runtime/legato-runtime --delivery` 和 `python3 runtime/tests/delivery_ui.py runtime/legato-runtime`。前者使用本机 Codex 与 Claude Code，测试沙箱只允许连接本机模拟接口。后者在临时仓库检查原生窗口操作与 Git 暂存内容。

## 遇到登录或额度问题

- 在运行服务的设备上用 `claude auth status` 或 `codex login status` 确认相应工具能看到登录。工具能识别账号时，服务端仍可能因余额、用量限制或所选模型拒绝请求。
- 一轮失败后用 `show 1` 核对 `turns` 中的任务状态及错误。失败的轮次保留在任务列表，不会作为已完成对话交给下一个工具。恢复账号可用性后自行决定是否重新发送。已暂停的排队任务需要显式恢复。

## 终端与服务

| 命令 | 行为 |
| --- | --- |
| `status` / `serve` / `stop` | 查询是否有本地执行进程，启动服务，或让服务停止取新任务并等待当前任务结束。待答题时可从另一个终端处理或取消 |
| `list` / `show 1` | 列出会话或查看某会话的任务、完整已完成消息、原生绑定及每轮交接位置 |
| `send 1 codex - --key review-v1` | 从标准输入读到 EOF 并入队。同一请求标识配相同参数可安全查询原任务 ID，参数冲突时报错 |
| `send 1 claude "继续" --queue` | 同一会话忙时显式排队，真正开始时才装配前序结果。不同会话可同时工作，默认最多四项 |
| `once` | 没有 serve 时处理一项就绪任务，返回会话快照。执行结果以 turns 内的 state 为准 |
| `events 3 0` | 读取任务 3 在事件 0 之后的第一批增量，最多 200 条。下一次传末条事件 ID |
| `inbox` / `answer 5 "v1"` | 读取全局待答问题和来源，用返回的请求 ID 作答。同一请求只有首份有效答案能被提交 |
| `cancel 3` | 请求停止任务 3。队列内可直接撤销。已派发时需要原生确认，无确认时标记 unknown |
| `release 1` | 核对异常结果后，释放该会话后续暂停的任务。不会重发失败的那一轮 |
| `reset 1 codex` | 空闲时解除指定入口的本地绑定，保留原文。下一轮重新建原生线程并交接已完成历史 |

多项问题用 `answer 5 '{"1":"v1","2":["a","b"]}'`。键以 inbox 中 fields 的 id 为准。命令行参数可能进入 shell 历史，敏感内容建议用 `-` 从标准输入读入。提交成功只表示写入队列，需看后续任务状态。

## 多实例轮次

启动 `serve` 后，可在另一个终端提交下列只读比较。请替换会话 ID。提交会调用两次本机 Harness。

```sh
./legato-runtime round 1 '{"mode":"compare","team":[{"harness":"codex"},{"harness":"claude"}],"text":"分别给出兼容旧客户端的建议"}'
./legato-runtime decisions
./legato-runtime show 1
```

- `round` 返回的 `turn` 是主会话里的轮次 ID。`mode` 可选 `compare` 或 `talk`，后者由第一个实例主持。第一个实例和第二个实例可以同名。每项都可指定 `model`、`effort` 和 `access`。运行中可显式指定 `"queue":true` 或 `"immediate":true`。
- `decisions` 返回等待选择的比较或暂停的讨论。`inbox` 仍列出问题和分项授权。成员使用 `members[].session`，核对当前候选版本使用 `members[].turn`。`show` 的主时间线看 `turns[].round.state`，每个成员另有自己的状态和历史。
- `decide 7 '{"action":"follow","member":3,"text":"补充测试"}'` 表示在第 7 轮追问成员 3。`decide 7 '{"action":"adopt","member":3,"turn":12}'` 只采纳已核对且无文件修改的结果。若有修改，请在界面检查并确认补丁。窗口与终端共用同一项决定。
- `review` 或 `fuse` 传 `sources` 成员 ID 数组、`prefs` 执行配置和 `text` 要求。讨论可 `pause`、`resume`、`intervene`、`invite`、`end`。详见[客户端操作与限制](../docs/macos.md)。

## 本地数据与出错恢复

使用 `--home 目录` 或环境变量 `LEGATO_HOME` 可指定单独的数据目录，服务与所有客户端须指向同一个目录。macOS 默认在 `~/Library/Application Support/com.legato.app`，Linux 默认在 `$XDG_DATA_HOME/legato` 或 `~/.local/share/legato`，Windows 默认在 `%LOCALAPPDATA%\Legato`。本地目录包含明文 SQLite 数据库及工作目录，使用本机权限保护，暂未加密。不要把它放入源码仓库或在多个设备间直接同步。

服务通过文件锁选定一个执行进程。开始运行后写入原生线程标识相关事件。只有成功完成的任务才会把用户原文、提问与回答、最终回复及该工具的位置放在同一个事务中提交。切换时只补齐缺失的消息，按 `handoff.transferred` 可查。Claude 以带来源的用户文本接收，Codex 尽量保留原有角色。这里的交接位置表示 Runtime 已派发并完成的范围，工具内部压缩及隐藏状态无法据此还原。

服务异常退出时，重启将遗留的 running、waiting 标成 unknown，撤回待答请求、丢弃该工具可能已变化的绑定，并将同会话后续排队的任务标成 blocked。异常输入仍可从 turns 查看。不会自动重复原生操作。Claude 执行中取消未取到原生回执时同样保留 unknown。操作前先核对原生记录。等待阻塞请求的时间不计入 300 秒通信空闲超时，非阻塞提问继续计时。

## 从源码构建

需要 Rust 1.89+、C 工具链和相应的本机 CLI。SQLite 随 Rust 依赖构建。使用 Claude 时另需 Node.js 与 SDK。开发版使用机器上的 Node.js，最终分发方式尚未确定。Codex 单独运行不需要 Node.js。

```sh
cargo build --release --locked
npm ci --prefix bridge --ignore-scripts --omit=optional --no-audit --no-fund
./target/release/legato-runtime doctor
```

将上面各条命令中的 `./legato-runtime` 替换为 `./target/release/legato-runtime`。Windows 的可执行文件加 .exe。程序查找 PATH 和常用位置，可通过 `LEGATO_CODEX`、`LEGATO_CLAUDE`、`LEGATO_NODE`、`LEGATO_BRIDGE` 指定受信任的绝对路径。macOS 在没有独立 Codex 时也检查已验证过的 ChatGPT 内置路径。原生配置由对应 CLI 管理。

## 验证

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
python3 tests/interaction_cli.py ./target/release/legato-runtime
python3 tests/mcp_cli.py ./target/release/legato-runtime --ui
python3 tests/local_cli.py ./target/release/legato-runtime
python3 tests/local_cli.py ./target/release/legato-runtime --projects
python3 tests/local_cli.py ./target/release/legato-runtime --permissions
python3 tests/local_cli.py ./target/release/legato-runtime --transport
python3 tests/local_cli.py ./target/release/legato-runtime --desktop --team-ui
python3 tests/local_cli.py ./target/release/legato-runtime --desktop --project-ui
python3 tests/local_cli.py ./target/release/legato-runtime --desktop
python3 tests/local_cli.py ./target/release/legato-runtime --workflow
python3 tests/local_cli.py ./target/release/legato-runtime --desktop --flow-ui
```

本地协议测试 `interaction_cli.py` 使用模拟 App Server。`mcp_cli.py` 使用真实 Codex CLI 和本地模拟 MCP 服务，加 `--ui` 需要 nsh。`local_cli.py` 集成测试要求 macOS、sandbox-exec、Python 3、已安装的 Codex、Claude Code 和 Node.js，以及上面的 npm 依赖。使用空 HOME、临时数据库、独立空工作区和只允许回环的网络策略。真实 CLI 连接模拟服务，检查原始请求的标记、会话恢复、重复投递、收件箱回传、活动轮中断与登录和额度错误的区分。测试不会验证商业账号或线上推理效果。

需要人工验收时，执行 `python3 tests/computer_use.py /绝对路径/Legato.app`。它使用临时资料库、本地模拟模型和当前 macOS 用户的真实 Computer Use 插件，默认仅请求获取 QQ 音乐窗口。可用 `--name` 和 `--bundle` 指定其他已安装应用。按提示分别在两个新会话中拒绝和允许。若服务复用了已有权限，没有出现新卡片，该次无法验证授权流程。

早期验证环境为 macOS 27.0.1 arm64、Rust 1.100.0、Node.js 26.11.1、Claude Code 2.1.328、Agent SDK 0.3.273。Codex 已测独立 CLI 0.172.0 和 ChatGPT 内置 CLI 0.177.4。存储测试和本地往返测试通过。v0.2 验收使用独立 Codex CLI 和 Claude Code。新增的项目工具、文本附件与压缩策略详见[客户端手册](../docs/macos.md)。
