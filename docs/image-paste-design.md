# FloatNote 悬浮便签图片粘贴功能 · 可行性评估与技术设计

> 状态：**设计阶段（仅可行性评估与方案设计，尚未进入代码实现）**  
> 关联代码基线：`src/note.ts`、`src/styles.css`、`src-tauri/src/storage.rs`、`src-tauri/src/desktop.rs`、`src-tauri/src/geometry.rs`、`src-tauri/tauri.conf.json`

---

## 1. 可行性总结

**结论：可行性高（无需破坏 `notes.txt` 纯文本基石与 `notes-history/` 本地 Git 历史），但必须绕开当前“纯文本光标偏移映射”与“Base64 内联存储”两个坑。**

核心原因与前提如下：
1. **不能把图片转成 Base64 直接写入 `notes.txt`**：`notes.txt` 每次失焦都会写入 `notes-history/` 做 `git diff --unified=0` 增量追踪（见 `src-tauri/src/storage.rs`），若写入动辄几百 KB 的 `data:image/...` 字符串，会导致 Git 仓库体积膨胀、历史记录输出被 Base64 乱码刷屏、`<textarea>` 编辑卡顿。
2. **文件落地目录已有现成机制**：所有用户数据集中于 `Store::dir`（由 `FLOATNOTE_DATA_DIR` / portable / `.floatnote-active-profile` 统一路由），可直接在同目录下扩展 `attachments/`（独立附件目录）。
3. **跨平台剪贴板能力完备**：在 Windows（WebView2）与 macOS（WKWebView）上，编辑态的 `paste` 事件均可通过 `event.clipboardData.items` 直接拿到截图与图片 `File`/`Blob`；阅读态或右键粘贴可通过 Rust 侧剪贴板命令补齐。

---

## 2. 现有代码约束盘点（必须正面解决的 5 个技术点）

| 约束位置 | 现状 | 图片粘贴带来的影响与约束 |
| --- | --- | --- |
| **正文字段与 Git 历史**<br>（`src-tauri/src/storage.rs`） | `notes.txt` 为纯 UTF-8 文本；`notes-history/` 仅 `git add -- notes.txt`；`import_from` 仅迁移 `notes.txt` / `config.json` / `notes-history/`。 | 图片二进制只能存放在外部 `attachments/` 目录；正文中最多保存轻量的引用标记（或完全独立于 `notes.txt`）；旧数据迁移需同步搬运 `attachments/`。 |
| **阅读态渲染与双击定位**<br>（`src/note.ts`） | 阅读态 `display.textContent = withFinalLine(saved)`，直接假设 `#note` 内只有**单个 `Text` 节点**（`display.firstChild`）来做双击 `caretPositionFromPoint` 偏移计算。 | 一旦阅读态混排 `<img>` 或富文本节点，`display.firstChild` 就不再覆盖全文偏移！需要改为“基于纯文本片段累计偏移”或“按行/片段计算 `data-offset`”。 |
| **窗口高度自适应测量**<br>（`src/note.ts` + `src-tauri/src/geometry.rs`） | `layout()` 依赖隐藏节点 `#measure` 测量高度；`#note` 字体大小动态随 `config.font_size` 变化。 | `#measure` 只算文字高度；如果阅读态显示缩略图，`#measure` 必须同步渲染相同尺寸占位框（固定高度或已知宽高比 `aspect-ratio`），否则窗口不会撑高或会不断触发二次 `fit_note`。 |
| **CSP 与资源协议**<br>（`src-tauri/tauri.conf.json`） | 当前 CSP 为 `img-src 'self' data:`，且未开启 `assetProtocol`，`dragDropEnabled` 为 `false`。 | 若要使用本地磁盘图片而不走巨大 Base64，有两条路：① 开启 Tauri `assetProtocol` 并放行 `img-src 'self' asset: http://asset.localhost data:`；② 通过自定义 Tauri 命令按需返回轻量压缩缩略图 / Blob URL（或自建轻协议）。 |
| **透明悬浮可读性与交互边界** | 浮窗背景几乎完全透明（`rgba(0,0,0,0.004)`），非编辑态单击按住直接 `startDragging()` 拖窗。 | 纯透明背景下图片可能融入桌面背景，缩略图卡片需要微妙半透明描边/圆角边框；点击缩略图预览（Lightbox）与拖拽窗口的手势需复用当前 `dragMoved` 判断逻辑。 |

---

## 3. 架构方案对比

### 方案 A：独立「贴图栏 / 附件区」模式（零侵入 `notes.txt`，最快上线）

类似于顶部 `#hud`（`status.d/`）与底部 `#widget-slot`（`widgets/vocab/`），在 `#note` 与 `#widget-slot` 之间或上方增加独立、可折叠的图片缩略图区（数据存于 `Store::dir/attachments/`）：

- **优点**：
  - **100% 零侵入**：完全不改 `notes.txt`、不影响 `<textarea>` 编辑逻辑、不破坏双击光标定位、不污染 `notes-history/` Git 历史。
  - **工作量小**：开发 + 测试约 0.5 ~ 1 天即可稳定交付。
  - **适合高频随手截图场景**：Ctrl+V 贴一张报错截图/临时参考图，点击放大、用完右键删除。
- **缺点**：
  - 图片不能精确锚定在某段文字的中间（属于便签级附件，而非段落内插图）。

---

### 方案 B：Markdown 内联引用 + 内容寻址附件库（长期体验最佳，推荐分步演进）

在 `notes.txt` 中只保留轻量的标准文本引用，例如：

```markdown
今天排查完问题，报错现场：
![截图 10:42](attachments/a3f9c21e.png)
下一步先改 storage.rs
```

对应真实文件落盘在 `Store::dir/attachments/a3f9c21e.png`。

- **优点**：
  - **编辑态保持纯粹**：`<textarea>` 里仍然只是一行纯文本标记，可直接选中、复制、剪切、随手调整位置到任意段落中间，外部编辑器打开 `notes.txt` 也完全可读。
  - **Git 历史干净**：`notes-history/` 的 diff 里只是清晰的一行 `+ ![截图](attachments/a3f9c21e.png)`，可完整回溯某张图是何时粘贴、何时删掉的。
  - **内容寻址去重**：以 SHA-256 前 12/16 位命名，重复粘贴同一张图不占额外磁盘空间。
- **缺点**：
  - 需要重构 `#note` 的渲染器与双击定位函数（从单文本节点升级为分段渲染 + 精确字符偏移反推），以及 `#measure` 同步尺寸计算。

---

### 推荐演进路线（先 B 还是先 A？）

考虑到 FloatNote 已有「纯文本便签 + Git 变更记录」的核心定位，**推荐最终采用方案 B（Markdown 行内引用 + `attachments/`）**；若追求极低风险敏捷上线，也可以先在底层做好统一的 `attachments/` 存储与剪贴板命令，前端第一版先支持“独立贴图条（方案 A）”验证 WebView2 图片显示与交互手感，再扩展为行内图文混排（方案 B）。下文按**完整推荐方案（方案 B）**给出具体技术设计。

---

## 4. 方案 B 详细技术设计

### 4.1 粘贴入口（双态支持）

1. **编辑态粘贴（零原生依赖，主路径）**：
   - 在 `<textarea id="editor">` 监听 `paste` 事件。
   - 检查 `event.clipboardData?.items`：
     - 若存在 `item.type.startsWith("image/")`（截图工具、浏览器复制图片、微信/QQ 截图均走此类型）：调用 `event.preventDefault()`，读取 `File` 的 `ArrayBuffer`（或经过前端 Canvas 预缩放），调用 Rust 命令 `save_pasted_image(bytes, mime, width, height)` 落盘。
     - 成功后在光标选区位置直接插入 `\n![图片](attachments/<hash>.<ext>)\n`（若前后已有换行则自适应不产生多余空行），触发 `scheduleFit()`。
     - 若剪贴板同时有 HTML/富文本和纯文本（普通复制文本），不拦截，保留浏览器默认粘贴纯文本行为。
2. **非编辑态快捷粘贴（增强体验）**：
   - 右键菜单增加「粘贴图片」或在阅读态按 `Ctrl+V` 时读取系统剪贴板图片（可引入轻量 `arboard` crate 或仅在点击「粘贴」时临时触发），无需先双击进入编辑态也能快速贴图，直接追加到文末。

### 4.2 图片存储、压缩与元信息

- **目录结构**（位于 `Store::dir` 下）：
  ```text
  <data_dir>/
  ├── notes.txt
  ├── config.json
  ├── notes-history/
  └── attachments/
      └── <sha256_16>.webp   # 或 .png
  ```
- **前端/后端尺寸控制**：
  - 单张粘贴原图若过大（例如 4K 屏截图 6~10MB），可在写入前或前端 Canvas 做安全限幅：默认限制长边不超过 `1920px`（保持清晰度同时把 PNG/WebP 体积压到 200~600KB 内），单文件硬上限如 `10MB`（超出提示拒绝），防止撑爆内存或磁盘。
- **扩展名支持**：`png` / `jpg` / `webp` / `gif`（仅白名单校验与路径穿越防护，文件名严格限定 `[a-f0-9]+\.(png|jpg|jpeg|webp|gif)`）。

### 4.3 前端安全加载方案（替代巨型 Base64）

对比两种方式：
1. **Tauri `assetProtocol`（推荐）**：
   - 在 `src-tauri/tauri.conf.json` 开启 `security.assetProtocol` 并将 `scope` 限制为 `$APPDATA/**`（或通过后端动态放行当前 `Store::dir/attachments` 范围），同时将 CSP `img-src` 调整为 `'self' asset: http://asset.localhost data:`。
   - 前端直接 `<img src={convertFileSrc(absAttachmentPath)} loading="lazy" />`，WebView2 / WKWebView 原生流式解码，**IPC 零拷贝、内存占用最低**。
2. **Fallback 命令（受限目录/自定义 `FLOATNOTE_DATA_DIR` 兜底）**：
   - 若用户通过 `FLOATNOTE_DATA_DIR` 将数据放在任意便携目录且尚未纳入静态 scope，可在 Rust `setup()` 中通过 `app.asset_protocol_scope().allow_directory(store.dir.join("attachments"), false)` 动态授权！这是 Tauri v2 原生支持的能力，既安全又能完美兼容便携版和 `import_from` 切换的 profile 目录。

### 4.4 阅读态渲染、高度自适应与光标偏移映射

这是方案 B 最关键的 3 个实现细节：

1. **段式安全解析器（纯白名单，拒绝任意 HTML 注入）**：
   - 使用正则按行或按 token 匹配严格受限语法：`!\[([^\]]*)\]\((attachments\/[a-f0-9]+\.(?:png|jpg|jpeg|webp|gif))\)`。
   - 解析结果为 `Array<{ type: "text"; value: string; start: number; end: number } | { type: "image"; alt: string; relPath: string; start: number; end: number }>`。
   - 文本部分仍使用 `.textContent` 渲染（保持 100% 防 XSS 与现有文字描边 `.note-text` 一致）。
2. **双击任意位置进入编辑态的精准定位**：
   - 当前 `note.ts` 通过 `display.firstChild` 判断偏移会失效。
   - 改造方案：每个文本片段 `<span>` 携带 `data-start`（在 `saved` 原文中的起始字符索引），图片卡片携带 `data-end`（标记结尾字符索引）。双击命中某文本节点时，真实偏移 = `Number(span.dataset.start) + localOffset`；双击命中图片卡片，直接定位到图片语法行末尾进入编辑态。
3. **缩略图高度锁定与 `#measure` 同步**：
   - 浮窗宽度窄（默认 `360px`），行内缩略图采用固定高度盒子或限高自适应容器（例如 `max-width: 100%; max-height: 150px; border-radius: 6px; border: 1px solid rgba(255,255,255,0.28)`），并给未加载完的图片设置占位高（或在 Markdown/轻量缓存中记录 `aspect-ratio`，或图片 `onload` 后触发一次 `scheduleFit()`）。
   - `#measure` 同步运行相同的分段渲染器（图片替换为同尺寸占位块），确保 `fit_note` 计算的窗口高度与阅读态像素级一致，不裁剪、不闪烁。

### 4.5 大图预览、删除与孤儿图片清理（GC）

1. **单击 / 右键缩略图交互**：
   - 由于 `surface` 按住拖拽超过 `4px` 会触发 `startDragging()`，图片元素保持同样规则：仅在 `!dragMoved` 的 `click` 时打开预览！
   - **预览方式**：
     - 轻量化做法：复用 `settings` 独立窗口机制或新增无边框 `lightbox` 预览窗（不影响透明小浮窗原本的小巧尺寸，不会因为要看 1920px 大图而把便签本身撑满屏幕）。
     - 右键缩略图菜单支持：「打开原图」「复制图片到剪贴板」「从便签移除」。
2. **孤儿附件清理（安全第一）**：
   - 用户可能在编辑框里按退格键直接删掉了 `![图片](attachments/xxx.png)` 文本，如果立刻物理删除磁盘文件，万一用户去 `notes-history` 看历史或 Ctrl+Z 撤销就会丢图。
   - **建议策略**：
     - 正文删除引用时，**不立即删除物理文件**；
     - 仅提供手动清理（在「数据与迁移」设置页加一个「清理未被引用的旧图片（>7 天）」，统计可释放体积），或在引用消失超过宽限期（如 30 天）且不在近期修改中再提示清理，彻底杜绝误删。

### 4.6 数据迁移与 `desktop.rs` 兼容性

- `Store::inspect_import` 与 `Store::import_from`（`src-tauri/src/storage.rs`）：同步检测并安全复制 `attachments/` 目录（延续现有 `copy_entry` 跳过符号链接的安全策略），保证从旧版或便携版导入数据时图片不丢失。
- **拖拽防冲突**：保持 `dragDropEnabled: false` 或未来仅在编辑态开启系统文件拖入，避免干扰窗口拖拽体验。

---

## 5. 分阶段实施建议

| 阶段 | 目标 | 预计改动面 | 验收标准 |
| --- | --- | --- | --- |
| **Phase 1：存储与粘贴闭环** | `attachments/` 落盘、`asset_protocol_scope` 动态授权、编辑态 `Ctrl+V` 贴图并插入引用、阅读态显示限高缩略图、`#measure` 对齐。 | `tauri.conf.json`、`storage.rs`、`desktop.rs`、`note.ts`、`styles.css` | 截图 `Ctrl+V` 进编辑框生成文件；失焦后浮窗清晰展示缩略图；窗口自适应不遮挡；`notes-history` 仅记文本行。 |
| **Phase 2：大图预览与双击定位修复** | 独立预览窗看原图、段落文本片段精确双击定位、点击图片不误触拖动窗口。 | `desktop.rs`、`note.ts`、`panel.ts` | 点击缩略图弹出独立清晰大图；双击图片后方文字光标精准落位；拖拽移动浮窗手感不受影响。 |
| **Phase 3：迁移、GC 与右键粘贴** | `import_from` 同步 `attachments/`、设置页闲置附件统计与清理、非编辑态直接右键粘贴截图。 | `storage.rs`、`panel.ts`、`note.ts` | 导入旧目录后图片完好；未引用图片可按宽限期安全清理。 |
