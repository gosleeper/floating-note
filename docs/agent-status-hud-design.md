# FloatNote Agent Status HUD 设计方案

## 1. 背景与设计目标

在多 Agent（Claude Code、Codex、pi、Antigravity、Cursor 等）并行开发时，等待模型输出的 15 秒～3 分钟属于高频碎片时间，用户主要面临两个痛点：

* **轮询焦虑**：需要反复切窗口确认各会话是否完成或卡在审批。
* **上下文失忆**：切回某个会话后忘记当前任务进度、验收重点，或等待期间想到的下一轮补充 Prompt 没地方暂存。

**核心目标**：在不破坏 FloatNote「极简透明、`notes.txt` 纯文本 + 本地 Git 历史」定位的前提下，将悬浮便签升级为双区透明 HUD：

* **上半区（Agent 写，人只读/消掉）**：实时展示各并行 Agent 的运行状态，替代弹窗和人工轮询。
* **下半区（人写，保留原样）**：继续由 `notes.txt` 驱动，承担任务备忘与外置 Prompt 队列。

### 职责边界（Non-Goals）

* FloatNote 不直接适配任何特定 Agent 的内部协议或日志格式，只定义极简本地状态契约。
* 外部 Agent 禁止写入 `notes.txt`，避免并发覆盖冲突和污染 `notes-history/` 的 Git 提交记录。
* FloatNote 不负责管理 Agent 进程生命周期，仅做状态展示、提醒与人工归档。

## 2. 总体架构与数据流

```mermaid
%%{init: {'theme': 'base', 'themeVariables': { 'primaryColor': '#ffffff', 'primaryTextColor': '#000000', 'primaryBorderColor': '#000000', 'lineColor': '#000000', 'secondaryColor': '#f5f5f5', 'tertiaryColor': '#ffffff' }}}%%
flowchart LR
    A1[Claude Code / Codex<br/>原生 Hook] --> C1[floatnote-ctl CLI]
    A2[pi / 通用 CLI Agent<br/>扩展或 Shell Wrapper] --> C1
    A3[Antigravity / Cursor<br/>MCP + Global Rules] --> C2[轻量 MCP Server]
    A4[IDE 插件 / 远程 SSH<br/>可选] --> C3[Local HTTP API<br/>127.0.0.1]

    C1 -->|原子写入 tmp->rename| D[(status.d/*.json)]
    C2 -->|原子写入 tmp->rename| D
    C3 -->|原子写入 tmp->rename| D

    D -->|File Watcher + 防抖| UI[FloatNote 顶部 HUD 状态栏]
    N[(notes.txt)] -->|原有读写 + Git| UI2[FloatNote 底部手写备忘区]
```

## 3. 核心协议设计：`status.d/` 状态投递箱

### 3.1 数据目录结构

在现有应用数据目录下新增 `status.d/` 目录，遵循「一个会话一个 JSON 文件」原则以彻底消除并发写锁冲突：

```text
<FloatNote Data Dir>/
├── notes.txt              # 人类手写正文（原有）
├── config.json            # 外观、快捷键与新增 HUD 配置（向后兼容）
├── notes-history/         # 仅跟踪 notes.txt 的 Git 历史（原有，绝不纳入 status.d）
└── status.d/              # 新增：Agent 状态文件目录
    ├── claude-order.json
    ├── codex-test.json
    └── ag-ui.json
```

### 3.2 状态文件 Schema（`<sanitized-id>.json`）

```json
{
  "id": "claude-order",
  "agent": "claude",
  "state": "waiting",
  "summary": "订单统计 SQL 已重构，等你确认迁移脚本",
  "updated_at": 1764518400,
  "ttl_sec": 3600
}
```

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `id` | string | 是 | 会话唯一标识，建议默认规则 `<agent>-<repo或branch>`，文件名仅允许 `[a-zA-Z0-9_-]` |
| `agent` | string | 是 | Agent 标识（如 `claude`、`codex`、`pi`、`antigravity`） |
| `state` | enum | 是 | 固定 4 种状态：`running` / `waiting` / `done` / `error` |
| `summary` | string | 是 | 单行短摘要（建议前端截断展示，上限 120 字符） |
| `updated_at` | integer | 是 | Unix 秒级时间戳，用于排序、耗时展示与过期判断 |
| `ttl_sec` | integer | 否 | 过期时间（秒），缺省取全局配置（默认 3600） |

### 3.3 一致性与容错约束

* **原子写入**：所有写入端必须先写 `status.d/.<id>.json.tmp`（或同目录隐藏临时文件），再原子 `rename` 覆盖 `<id>.json`，防止 File Watcher 读到半截内容。
* **读端容错**：解析单文件 JSON 失败、字段缺失或非法 `state` 时，静默跳过该文件并记录本地调试日志，绝不阻塞其他状态项或导致界面异常。
* **僵尸状态清理**：当 `now - updated_at > ttl_sec` 时，前端自动置灰降权或隐藏（可配置是否自动清理过期文件）。
* **向后兼容**：`status.d/` 不存在或为空时，顶部 HUD 区域完全不占高度，界面行为与旧版本 100% 一致。

## 4. 外部通用接入层（三种入口 + 四层适配策略）

FloatNote 协议本身只需文件读写，在此之上按优先级提供三个薄接入入口：

### 4.1 入口规范

* **CLI 工具：`floatnote-ctl`（P0 主力）**
  负责定位数据目录（支持环境变量 `FLOATNOTE_DATA_DIR` 或 `--data-dir` 覆盖）并执行原子写入：

```bash
# 写入/更新状态
floatnote-ctl set --id claude-order --agent claude --state done --msg "单测 12/12 通过"

# 清除状态
floatnote-ctl clear --id claude-order

# 查看当前有效状态（便于调试与脚本验收）
floatnote-ctl list
```

* **轻量 MCP Server：`floatnote-mcp`（P1 通用兜底）**
  仅暴露两个工具，底层直接调用同一原子写入逻辑：
  * `floatnote_set_status(id, agent, state, summary, ttl_sec?)`
  * `floatnote_clear_status(id)`
* **本地 HTTP 接口（P2 可选扩展）**
  默认关闭，在 `config.json` 中开启后仅绑定 `127.0.0.1:<port>`，校验随机生成的本地 Bearer Token：
  * `POST /v1/status`
  * `DELETE /v1/status/:id`
  * `GET /v1/status`
  适用于 IDE 插件、浏览器扩展，以及通过 SSH 端口转发推送远程服务器/容器内的 Agent 状态。

### 4.2 各家 Agent 接入选项矩阵

| 接入层级 | 适用对象 | 实现方式 | 特点与取舍 |
| --- | --- | --- | --- |
| L1：原生 Hook → CLI | Claude Code、Codex (`notify`) | 将生命周期事件（开始、等待输入、结束）直接绑定 `floatnote-ctl` | 100% 准时、零 Token 消耗；摘要信息较粗 |
| L2：扩展 / Shell Wrapper → CLI | pi、各类终端 CLI Agent | 利用插件钩子或 10 行 shell 包装器（启动写 `running`，退出按退出码写 `done`/`error`） | 不依赖工具版本，进程级兜底可靠 |
| L3：MCP + 全局 Rules | Antigravity、Cursor 等支持 MCP 的 Agent | 在全局 Rules / `AGENTS.md` 约定开工、卡点、完工时调用 `floatnote_set_status` | 跨工具最通用、能输出高质量人类可读摘要；依赖模型遵从度 |
| L4：Hook + MCP 混用（推荐） | 同时支持两者的主力工具 | Hook 兜底状态流转（确保不漏报 `waiting`/`done`），MCP 补充语义摘要 | 兼顾确定性与信息密度 |

## 5. 桌面端 UI、交互与配置选项设计

### 5.1 顶部 HUD 渲染规范

* **视觉映射**：沿用无边框文字 + 描边风格，用紧凑单行展示，支持按状态区分颜色：
  * `running`：半透明灰（低干扰），可选展示已运行时间（如 `42s`）
  * `waiting`：琥珀黄（高优先级，等人审批/输入）
  * `done`：亮绿（待验收）
  * `error`：警示红（异常中断）
* **排序规则**：优先级 `waiting > error > done > running`，同优先级按 `updated_at` 倒序。
* **非打断式微提醒**：当外部写入导致某条状态流转为 `waiting` / `done` / `error` 时，仅对该行文字描边执行 2 秒柔和脉冲高亮，不弹系统级通知窗口。

### 5.2 交互增强（均作为可开关选项）

| 功能项 | 交互行为 | 解决的碎片等待痛点 |
| --- | --- | --- |
| 单击消掉已完成项 | 激活态下单击 `done`/`error` 状态行的关闭区，直接删除对应 `status.d/<id>.json` | 验收完毕一键清屏，保持悬浮区高信噪比 |
| 鼠标穿透模式（Click-through） | 常态下鼠标点击直接穿透到底层 IDE/浏览器；按全局快捷键切换为可编辑/可拖动激活态，`Esc` 或失焦自动退回穿透态 | 防止写代码时误触透明便签导致编辑器失焦 |
| 外置 Prompt 队列快复制 | `notes.txt` 中约定 `>` 开头的行视为待发草稿；激活态下单击行首标记即可一键复制到剪贴板 | 等待模型期间随手记下追问，模型停下后 1 秒粘贴 |

### 5.3 `config.json` 扩展字段（向后兼容）

缺失以下字段时自动回退默认值，保证旧版配置文件无缝升级：

```json
{
  "statusHud": {
    "enabled": true,
    "defaultTtlSec": 3600,
    "hideExpired": true,
    "pulseOnChange": true
  },
  "interaction": {
    "clickThrough": false,
    "quickCopyPrefix": ">"
  },
  "localApi": {
    "enabled": false,
    "port": 17321,
    "token": ""
  }
}
```

## 6. 分阶段开发路线图

为控制改造成本，建议按三个独立可交付阶段推进：

### Phase 1：最小可用闭环（MVP）

* 桌面端实现 `status.d/` File Watcher（带 100ms 防抖与异常容错）及顶部 HUD 状态栏渲染。
* 桌面端支持激活态一键清除单条状态（删除对应 JSON）。
* 提供 `floatnote-ctl`（`set` / `clear` / `list`，含原子写入与数据目录自动发现）。
* 仓库 `examples/` 下提供 Claude Code Hook、Codex `notify` 及通用 Shell Wrapper 配置模板（覆盖 L1、L2）。

### Phase 2：防打断体验打磨

* 实现状态变更 2 秒描边脉冲提醒与 TTL 过期置灰/自动隐藏。
* 实现鼠标穿透模式（Windows / macOS 窗口属性切换）及右键菜单/托盘开关。
* 实现 `notes.txt` 中 `>` 前缀草稿行的激活态一键复制。

### Phase 3：全工具生态打通

* 提供独立轻量的 `floatnote-mcp` 包与 `AGENTS.md` 全局规则模板。
* 桌面端按需启用 `127.0.0.1` Local HTTP API（含 Token 鉴权），支持 IDE 插件与远程会话推送。

## 7. 验收标准（可自动化/CLI 验证）

* **Git 历史完全隔离**：连续执行 20 次 `floatnote-ctl set` 和 `clear` 后，检查 `notes-history/` 的 `git log` 与 `git status`，确认无任何新增提交或未跟踪状态文件。
* **原子写入与容错**：并发执行多个 `floatnote-ctl set` 进程，并手动在 `status.d/` 放入损坏的 JSON 文件，验证有效状态全部正常渲染、应用不崩溃、无文件损坏。
* **空状态无感兼容**：清空或删除 `status.d/` 后重启 FloatNote，确认顶部 HUD 不占视觉空间，原有拖拽、双击编辑、滚动与快捷键行为无回退。
* **TTL 过期行为**：写入一条 `updated_at` 超过 `ttl_sec` 的测试 JSON，确认界面按配置正确置灰或隐藏。
* **穿透模式闭环**：开启 `clickThrough` 后点击便签区域能正常选中底层代码；按下全局快捷键可进入编辑并修改 `notes.txt`；按 `Esc` 保存并立刻恢复鼠标穿透。
