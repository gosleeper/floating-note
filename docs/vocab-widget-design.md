# FloatNote 第三区（Widget Slot）与离线 Anki 背单词设计

## 1. 设计目标

在不安装独立 Anki 客户端的前提下，直接复用外部社区已有的 Anki 牌组资源（`.apkg` / `.tsv` / `.csv`），在 FloatNote 底部新增可扩展的第三区（`#widget-slot`），将等待 Agent 执行的碎片时间转化为轻量背词时间。

### 核心原则

* **三区职责严格隔离**：
  * 顶部 `#hud`：只读展示 `status.d/*.json` 的并行 Agent 状态；
  * 中间 `#note`：保持原有 `notes.txt` 纯文本 + `notes-history/` Git 历史；
  * 底部 `#widget-slot`：独立托管于 `widgets/` 目录，绝不写入 `notes.txt` 或触发 `notes-history/` 提交。
* **零占位兼容**：未导入词库或关闭/收起模块时，`#widget-slot` 高度为 0，老用户界面无任何变化。
* **透明融合**：不原样嵌入 Anki 自带白底 HTML/CSS，而是在导入时清洗提取语义字段（单词、音标、释义、例句、音频），统一按主便签字号、描边、不透明度与浅/深色自适应渲染。

## 2. 目录结构

```text
<FloatNote Data Dir>/
├── notes.txt                  # 手写便签（原有）
├── config.json                # 新增 widgets 配置字段（向后兼容）
├── notes-history/             # 仅跟踪 notes.txt 的 Git 历史
├── status.d/                  # 上半区 Agent Status HUD
└── widgets/
    └── vocab/
        ├── index.json         # 牌组列表与 activeDeckId
        ├── decks/<id>.json    # 清洗后的词卡 JSON
        ├── progress/<id>.json # SM-2 复习进度与当日计数
        └── media/<id>/        # 提取出的音频片段（按需导出，单文件 <= 2MB）
```

## 3. 离线 `.apkg` 解析规范（`src-tauri/src/anki.rs`）

* **数据库兼容**：
  * 优先解压 Anki 2.1.50+ 的 Zstd 压缩库 `collection.anki21b`（Schema 18：`notetypes` + `fields` + `decks` + `notes`）；
  * 向下兼容经典 `collection.anki21` 与 `collection.anki2`（Schema 11：`col.models` / `col.decks` JSON + `notes`）；
  * 自动跳过 Anki 占位提示卡（`"Please update to the latest Anki version"`）。
* **媒体清单兼容**：
  * 同时支持经典 JSON `media` 映射表与新版 Zstd 压缩 Protobuf `MediaEntries` 映射表；
  * 仅提取 `[sound:...]` 引用的白名单音频（`.mp3/.ogg/.wav/.m4a/.webm/.aac`），无音频卡片在播放时自动降级为系统/WebView 英文朗读。
* **文本清洗**：
  * 移除 `<style>` / `<script>` 代码块、HTML 标签与 `[sound:...]` 标记；
  * 解码常见 HTML 实体，解析 Anki Cloze 填空语法（`{{c1::answer::hint}}`）。

## 4. 复习调度（`src-tauri/src/vocab.rs`）

采用轻量 **SM-2 + 短期重学** 算法：

* **4 档评分**：`1=重来 (1m)`、`2=模糊 (10m / 1.2x)`、`3=认识 (1d -> 6d -> interval * ease)`、`4=简单 (4d -> interval * ease * 1.3)`，`ease` 下限 1.3。
* **队列顺序**：已到期复习卡 → 当日配额内新词（支持「再学 5 张」临时扩容） → 15 分钟内即将到期的短期重学卡。
* **Agent 等待联动**：支持开启「仅在有 Agent 运行时自动弹出」，当顶部 `#hud` 出现 `running` 状态时自动展开背词区。
