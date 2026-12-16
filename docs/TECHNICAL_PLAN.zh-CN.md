# opentool-server-word 技术方案

状态：首个可运行实现已交付。候选库调查日期：2026-10-28（Asia/Singapore）。当前操作矩阵以 [中文版 README](../README-zh_CN.md) 为准。

Windows 文件系统适配与当前验证范围见 [Windows 适配说明](WINDOWS.zh-CN.md)。下文的 2026-10-28 验证记录保留为历史结果。

2026-12-15，服务和独立验证程序均已使用 crates.io 的 `opentool-rust 0.2.0`。[复测结果](../research/results/probe.json)显示成功响应已返回 `jsonrpc: "2.0"`，仍省略 `error` 字段。服务继续使用现有 HTTP 适配层。

## 实施状态（2026-10-28，历史记录）

- 已实现 Rust HTTP Server、OpenTool 1.0.0 `load/call/version` 路由、工具定义、错误映射和 API key 边界。复用 `opentool-rust 0.1.0` 的 `Tool` trait；因 SDK 默认 JSON-RPC envelope 与 1.0.0 不一致，HTTP 边界由 Axum 适配。
- 新建文档使用 `office_oxide 0.1.15` 的 `DocxWriter`。已有 DOCX 由本项目自有 ZIP/OPC 部件存储、`quick-xml` 结构索引和局部 WordprocessingML 编辑器读写；不调用候选库重建已有包。
- 已实现创建/打开/关闭、信息/读取/搜索/替换、段落/标题/基本表格/PNG-JPEG 图片/局部样式/页面设置/核心属性、统一保存和基础验证。页眉页脚内容编辑、完整 OOXML schema 验证和视觉分页未实现。
- 验收样本为 7 个合成 DOCX；当前测试结果为 4 个单元测试和 11 个集成测试。覆盖未修改 OPC 部件内容保留、跨 Run/Unicode 精确替换、基础结构编辑、文件冲突和协议 envelope。未覆盖真实 Word 渲染、Linux 主机执行、完整恶意 ZIP/XML 攻击集、故障注入或真实用户文档回归。
- 保存会重新压缩所有 ZIP 部件；未修改部件的解压后内容保持不变，不承诺原始压缩流/中央目录字节不变。会话基线比较文件哈希、大小、设备和 inode；未实现跨进程路径锁或内容 compare-and-swap。
- 文件句柄安全目前实现于 Unix；在 macOS 完成编译/测试。Dockerfile 提供 Linux 构建路径，但本次未在 Linux 主机执行构建/测试；非 Unix 明确不支持。

下文保留候选调查和总体设计理由。凡与本节及 README 的当前实现状态不一致的内容，按“后续设计目标”理解，不能当作已实现能力。

## 1. 结论与已确认需求

采用纯 Rust、原生 DOCX、工作副本编辑、显式统一保存的方案。运行时不依赖 Microsoft Office、LibreOffice、Python、Node.js 或外部渲染程序。

**DOCX 新建库选择 `office_oxide 0.1.15`；已有文件读取和修改使用本项目自己的受限 OPC/WordprocessingML 层。** 调查发现没有一个候选库满足“读取后编辑保存并保留未知结构”的验收条件，所以实现没有把一个有丢失风险的通用文档 IR 当作已有文档回写源。`docx-rs` 不进入已有文档保存路径；OpenOOXML 因多 Run 能力与保真问题暂不作为写入引擎。

这不是“找到一个 Rust 库就支持所有要求”。三个候选都没有通过本项目全部编辑保真条件；因此首版用库创建新文档，并实现受限的 WordprocessingML 编辑器。实现只广告通过回归验证的操作。

验收以结构、内容、关系、未修改部件保留为主。视觉布局、分页、字体替代、目录页码重算不作第一阶段承诺。每项功能独立通过测试才进入工具能力清单。

## 2. 实际验证范围与证据

### 2.1 环境与固定版本

- macOS ARM64，`rustc 1.95.0`，`cargo 1.95.0`。
- crates.io：`betteroffice-docx = 0.5.1`、`office_oxide = 0.1.15`、`docx-rs = 0.4.22`、`opentool-rust = 0.1.0`。
- 同时核查 GitHub 主分支；发布包与主分支不同，因此以发布包重跑结果为主要依据。
- 完整依赖锁定在 `research/probe/Cargo.lock`。

OpenOOXML 的发布版和本次主分支在该工具链上均因 `usize::isolate_lowest_one` 触发 E0658。后续保真测试使用隔离副本的一行等价兼容修补：`index & index.wrapping_neg()`。未修改 Cargo 全局缓存中的源文件。该结果仅说明对当前验证工具链的兼容性，不推断所有更新工具链都无法编译。原始失败及补丁见 `research/results/openooxml-unmodified-build.txt`。

### 2.2 样本与测试

14 个程序生成的 DOCX 样本：纯文本、多级标题、表格、图片、页眉页脚、复杂样式、跨 Run、未知 XML、自定义部件、制表符边界、域边界、替代命名空间前缀，以及带 `w14:paraId` 的单 Run / 多 Run 对照。部分特征组合在同一综合样本中。

每个候选执行打开、无编辑保存、编辑保存；另测试 `office_oxide` 和 `docx-rs` 从零创建。对输出检查 ZIP CRC、XML 可解析性、部件增删、原始部件字节差异、表格/图片/段落计数及内容哨兵。

另外实现局部补丁可行性原型，5 项 Rust 测试覆盖跨 Run 与中文、XML 转义、重复匹配、制表符屏障、域拒绝、空查找拒绝；Python 检查包级保留结果。机器可读结果：

- `research/results/probe.json`：各引擎调用结果与拒绝原因。
- `research/results/comparison.json`：部件级差异与结构计数。
- `research/results/test.log`、`run.log`、`comparison.log`：执行记录。
- `research/results/main-snapshot/`：先前主分支对照结果，非最终发布版结果。

**局限：这是合成样本的可行性验证，不是完整 OOXML 合规认证，也没有验证 Word 实际打开、渲染或全部真实生产文档。** 未完成 Linux/Windows 编译、完整服务联调、安全攻击集、全部工具操作或性能基准；这些属于后续交付门禁。

### 2.3 候选库结果

| 项目 | 实际 Rust API | 许可证 | 当前维护证据 | 主要验证结果 | 决策 |
|---|---|---|---|---|---|
| OpenOOXML / BetterOffice | `Document::open`、`paragraphs`、`model_mut`、`replace_paragraph_text`、`save`、结构化/Markdown 导出 | Apache-2.0 | 主分支 2026-10-28 有推送；crates.io 有 0.5.1 | 修补后可读写；单 Run 且有 ID 的段落可修改；无原生 ID 的样本不能直接使用该便捷编辑接口；多 Run 被明确拒绝；无编辑保存有部分正文/页眉页脚被改写 | 暂不作为默认引擎 |
| docx-rs | `read_docx` → `Docx`，修改模型后 `pack`；`Docx::new` | MIT | 主分支最近推送 2026-10-17；crates.io 0.4.22，GitHub latest release 标签仍为 0.4.21 | 能读、能创建和追加；综合样本无编辑保存丢失未知 XML 和 `customXml/item1.xml`，图片部件改名；发布版域样本保存发生 panic 并留下 XML 不完整输出 | 不用于已有文档回写 |
| office_oxide | `Document::open`；`docx::edit::EditableDocx::{from_reader,replace_text,write_to,save}`；`docx::write::DocxWriter` | MIT OR Apache-2.0 | 主分支最近推送 2026-10-23；crates.io / GitHub 发布 0.1.15 | 能读、新建、跨 Run 替换、保存；正文外未改图片/样式/自定义部件保留；保存仍重写内容类型与关系；替换依赖字面前缀 `w:`，会误跨 tab / 域边界 | 复用读取、新建；编辑另设保真层 |

推送日期只能证明近期活动，不能等同于 API 稳定、生产成熟度或问题响应承诺。所有包均为 1.0 之前版本，升级必须重新跑保真矩阵。

无编辑保存时，OpenOOXML 修补版 14 个样本中 6 个全部原始部件内容相同；`office_oxide` 为 0/14（重写关系和内容类型），`docx-rs` 为 0/14。**XML 字节不同不自动等于语义丢失**；淘汰依据是具体编辑缺口和已观察到的数据丢失，而非仅按字节相同数量排名。

局部补丁原型：13 个安全样本无编辑时整个 DOCX 字节相同，编辑时变化仅限 `word/document.xml`；制表符样本不误匹配，替代前缀样本可修改，域样本明确拒绝。这个原型目前对整部件中的域保守拒绝；正式实现应缩小到目标段落/范围。

## 3. OpenTool 1.0.0 兼容设计

### 3.1 官方依据与现有 SDK 差异

官方项目为 `opentool-hub/opentool-spec`。通信规范当前标注 1.0.0，但主分支工具描述规范已经是 1.1.0；本项目使用历史 1.0.0 描述规范，不能仅把当前文档版本字段改成 1.0.0。

保留官方接口：

| 接口 | 行为 |
|---|---|
| `GET /opentool/version` | 返回服务版本；区分服务版本与描述规范版本 |
| `GET /opentool/load` | 返回 OpenTool 描述对象，`opentool: "1.0.0"` |
| `POST /opentool/call` | 官方 HTTP + JSON-RPC 工具调用 |

`opentool-rust 0.1.0` 已有 `Tool` trait、配置、CLI、HTTP server、错误类型等，可复用。但实际序列化输出 `jsonrpc: "2.0.0"`，且成功响应省略 `error`；官方通信规范要求 `"2.0"` 和成功响应 `error: null`。本次已用发布包实测确认。

方案是复用 SDK 的 Tool 分发与可用配置，在边界增加 `Protocol10Adapter`：仅提供上述三个规范路由和规范 DTO，调用同一 `Tool::call/load`。不直接使用存在这些差异的默认响应序列化，不复制整套 SDK，不引入 MCP 协议或自定义 `/tools/call` 包装。后续 SDK 修正并通过一致性测试后，可移除边界适配。

输入检查 `jsonrpc == "2.0"`、字符串 ID、对象 params（缺省为 `{}`）。输出保持规范中的 `result/error/id` 形状。暂不广告 JSON-RPC batch、notification、SSE 等未在目标通信规范中明确要求的扩展。验证真实官方客户端的请求、错误解析、鉴权格式，形成协议契约测试。

### 3.2 工具命名必须调整

官方 1.0.0 描述规范限制函数名为字母、数字、`_`、`-`，最长 64 字符，**不允许点号**。因此需求中的 `word.create` 等作为逻辑名称保留，线上注册名使用 `word_create`、`word_info` 等。默认不公开点号别名，避免广告不合规的函数。

参数描述使用官方 `parameters: [{name, schema, required, ...}]` 数组和 `return` 对象，不误用 MCP 的 `inputSchema` 或直接放 OpenAI `parameters` 对象。1.0.0 描述文档不使用 1.1 才出现的顶层 `server` 字段。

典型请求：

```json
{"jsonrpc":"2.0","method":"word_read","params":{"document_id":"doc_...","limit":100},"id":"read-1"}
```

典型响应：

```json
{"jsonrpc":"2.0","result":{"document_id":"doc_...","revision":3,"items":[],"next_cursor":null,"diagnostics":[]},"error":null,"id":"read-1"}
```

错误沿用协议的 `error.code` / `error.message`；文档领域错误建立稳定数字码与名称映射，例如 `REVISION_CONFLICT`、`LOCATOR_STALE`、`FILE_CHANGED`、`UNSUPPORTED_FEATURE`。不依赖未经协议定义的外层字段。合法参数调用发生错误时回显原调用 ID；JSON 不可解析时无法获得 ID 的处理遵循协议适配测试。

## 4. 分层架构

```text
Axum OpenTool HTTP adapter → opentool-rust Tool trait → WordTool
                                                     ↓
                                 Document session + revision lock
                                                     ↓
                              OPC ZIP parts + quick-xml indexes
                                                     ↓
                          local WordprocessingML edits + validator
                                                     ↓
                       Unix workspace handles + atomic same-dir save

office_oxide DocxWriter → only the initial package for new documents
```

### 4.1 原始包是唯一写入依据

保存原始 DOCX 快照作为冲突基线，并把各 ZIP entry 解压成部件字节存放于 `BTreeMap`。当前实现保存时会重新打包所有部件；未编辑部件的解压后字节不变，但压缩流、entry 次序及中央目录可能改变。无修改且无新建的 save 会跳过写盘。

建立带预算的、识别命名空间 URI 的 XML token 索引，记录节点字节区间、父子关系、Run 属性、文本映射。`quick-xml` 是解析基础，不使用正则表达式编辑 XML，也不硬编码 `w:` 前缀。

不经通用 DOM 全文序列化。将编辑变成相互不重叠的字节补丁，按从后向前的顺序应用；修改后重新解析目标部件并检查结构和关系。未知元素、属性、命名空间声明、原始未改子树保持原样。

XML 首期可编辑范围为支持的 UTF-8 Transitional WordprocessingML。发现其他编码、Strict OOXML 或不支持的兼容分支，返回能力诊断并拒绝写入，不能静默转换。允许未来逐项扩展。

### 4.2 第三方库隔离

当前实现不把 `office_oxide` 用作已有文档的读取或写回层。`Document::index` 使用 `quick-xml` 对 `word/document.xml` 的支持结构建立段落、Run、表格、图片和分节索引，OPC 关系和其他包部件直接由本项目处理。该索引是有意受限的投影，并非完整 WordprocessingML 对象模型。

新建使用 `DocxWriter` 生成基础 DOCX 后进入同一部件存储和保存流程；`word_create` 只产生脏工作副本，`word_save` 才写目标。尚未验证的 OOXML 节点保存时原样保留，但其语义不会自动纳入编辑索引。

## 5. 会话、定位与并发

### 5.1 会话生命周期

```text
word_open / word_create
  → document_id、revision=0、磁盘基线指纹
  → read/search → 编辑（revision 递增）
  → word_save → 更新磁盘基线、清除 dirty
  → word_close
```

`word_close` 默认拒绝关闭 dirty 会话；`discard:true` 才放弃。`word_read` / `word_search` 可按 path 打开一次性只读快照；所有编辑必须使用显式 `document_id`。`word_create` 的 title/author 可选；overwrite 默认 false，在保存时再次检查目标。

会话目前保存在进程内存，最多 16 个文档、总工作副本内存 512 MiB；单次文档编辑有 session mutex，batch replace 先在本地副本处理，全部成功后提交。没有磁盘检查点、空闲清理或服务重启恢复。document_id 随机生成；鉴权由 HTTP API key 提供，不把随机 ID 当作授权。

### 5.2 定位契约

返回给 Agent 的定位是服务生成的结构化对象，当前记录如下：

```json
{
  "document_id":"doc_...",
  "revision":7,
  "kind":"paragraph",
  "part":"word/document.xml",
  "path":[{"kind":"paragraph","index":12}],
  "fingerprint":"..."
}
```

指纹为目标节点原始 XML 片段的 SHA-256；路径目前只有 element kind/index 一步，不是完整 OPC 结构路径。表格单元格用 table locator 加 row/column 参数定位；搜索命中返回所在段落 locator 和字符偏移。

每次编辑必须提供 `expected_revision` 和目标定位。检查顺序为会话、版本、部件/路径类型、节点指纹、操作许可。旧版本默认直接拒绝，不模糊重定位。成功返回新 revision、受影响元素的新定位及变更摘要。修改后先前所有定位默认过期，Agent 可按返回的新定位继续操作或重新读取。

DOCX 的 `w14:paraId` 即使存在也只是辅助信息，不作为全局唯一身份。重新打开同一文件会产生新会话与新定位。

区分两种“章节”：`heading_id` 是逻辑标题与下属内容范围；`section_id` 是 OOXML `sectPr` 所表示的页面分节。`word_info` 分别返回 `outline` 和 `sections`，不能混用。

### 5.3 并发规则

同一会话由 mutex 串行操作；每个编辑带 revision 检查。不同会话之间没有目标路径锁。原位保存用初次读取的文件身份、长度和内容哈希做冲突检查；变化时返回 `FILE_CHANGED`，不自动合并。保存目前没有幂等键。

## 6. 工具与参数方案

以下为**当前实现矩阵**。所有编辑操作使用 `document_id` 和 `expected_revision`；针对段落、表格、图片、分节的目标编辑传入带 revision 和 fingerprint 的 locator。具体参数定义见 OpenTool 工具表。

| 逻辑工具 → 注册名称 | 基础能力 | 主要输入/边界 |
|---|---|---|
| `word_create`、`word_open`、`word_close` | 新建工作副本；edit/read_only 打开；脏文档需显式丢弃才能不保存关闭 | DOCX 文件；`overwrite` 默认 false |
| `word_info`、`word_properties` | 标题/作者、计数、大纲、分节、文件大小和核心属性读写 | 当前分节 locator 可用于页面设置 |
| `word_read` | 文档/段落/指定标题章节/表格；JSON 或 Markdown；offset/cursor 和 max_bytes 分页 | `selector`、`format`、limit/offset/cursor |
| `word_search`、`word_replace` | 大小写敏感字面搜索、上下文、段落定位；first/all/batch 替换 | 搜索最多返回 1000 匹配并标记截断；替换带 revision |
| `word_paragraph`、`word_heading` | 段落 insert/append/update/delete/move；标题 insert/update/delete | 标题级别 1..9；段落移动限定同一正文或表格单元格 |
| `word_table` | create/read/set_cell/insert/delete row/column | 规则网格；合并和嵌套结构拒绝编辑 |
| `word_image` | inspect/insert/delete 绘图实例 | PNG/JPEG 行内图片；删除保留媒体与关系 |
| `word_style` | 字体、字号、粗体/斜体、颜色、对齐、行距、段落间距 | 修改目标段落的局部格式，不改 `styles.xml`；标题级别经 `word_heading` 设置 |
| `word_page` | 页面宽高、方向、页边距 | 针对一个 `section_index` 或 section locator；单位 mm |
| `word_save` | 原路径保存、另存为、可选备份 | 原路径保存检查基线；另存为默认不覆盖 |
| `word_validate` | ZIP CRC、必要部件、XML 良构、内部关系目标 | 不执行完整 ECMA-376 schema/视觉验证 |
| 页眉/页脚编辑 | **未注册 / 未支持** | 对既有包仅保留相关部件 |

每个工具的操作 schema 要对 action 的参数组合做运行时严格验证。OpenTool 描述规范能表示的部分使用原生 Schema Object；不能表示的交叉约束写入说明并在服务端验证，不能依赖 LLM 自觉遵守。

## 7. 读取、搜索与跨 Run 替换

### 7.1 读取与分页

`word_read` 投影普通段落、标题和表格；表格单独读取时带行列文本。JSON 可包含 locator，Markdown 是面向 Agent 阅读的有损文本视图。图片详情由 `word_image` 的 `inspect` 返回；页眉页脚内容不在读取投影中。

`word_read` 支持 limit、offset、cursor 和 max_bytes。大段落按 Unicode 字符拆成带 continuation 元数据的片段；cursor 编码 document_id、revision、下一位置，revision 变化时拒绝继续。cursor 是位置令牌，不是鉴权签名。`word_search` 目前上限 1000 个命中，超出时以 `truncated: true` 标记，没有 search cursor。搜索结果含 Unicode 字符偏移和命中长度；`word_replace.match_offset` 可结合 locator 和同一 `find` 文本精确替换该命中。

### 7.2 搜索语义

搜索大小写敏感、字面匹配，不跨段落和 `w:t` 文本片段屏障；普通格式 Run 边界不会阻断。tab/换行、超链接等被当作边界处理。每个命中给出文本、段落字符偏移、上下文、locator 和可编辑状态。Unicode 偏移按 Unicode 字符计数，不做规范化。

### 7.3 替换行为

`word_replace` 支持 first/all、段落/文档范围和 1..100 条 batch 规则；规则失败时不会提交已处理的前序规则。每个规则沿普通文本 Run 匹配 `w:t`，跨 Run 匹配可以成功，但不会跨段落、域、tab、break 等屏障。新文字继承匹配起点 Run 的局部格式；非匹配 Run 属性原样保留。XML 文本进行转义，保留前后空白时设置 `xml:space="preserve"`。

目标段落含字段/修订/内容控件等被标记结构时拒绝替换。搜索和替换为字面、大小写敏感语义；新输入中的 tab/换行不转换为 Word 的专用结构节点，应使用段落/表格工具表达结构性内容。

## 8. 结构操作的保真约束

- **段落/标题**：插入、更新、删除、移动以原始段落 XML 片段为单位；段落移动只允许同一正文/单元格范围，删除最后一个单元格段落或拥有分节属性的段落会拒绝。标题识别 Heading1..9、outline level；更新可同步文本和标题级别。
- **表格**：支持规则网格的基本增删改查；合并格、嵌套或非规则网格不承诺结构编辑。修改后必须通过文档包基础验证。更复杂的 `tblGrid`、宽度继承和单元格合并语义仍需扩展样本验证。
- **图片**：添加唯一媒体路径和关系 ID，登记 PNG/JPEG 内容类型，插入 inline DrawingML。删除移除绘图实例但保留媒体部件/关系，避免删掉被共享引用的图片；因此可能产生孤立包资源。
- **样式**：修改目标段落的 `pPr/rPr`，所有含文本的普通 Run 获得用户请求的局部文本格式；不写共享样式定义。字体同时设置 ascii/hAnsi/eastAsia，字号为半点单位，颜色为 RGB。
- **页眉页脚**：已有部件和关系在不编辑时保留；无内容编辑工具。
- **页面**：按 `sectPr` 修改 `pgSz/pgMar`，尺寸和边距以 mm 输入、twips 存储；横向/纵向会同步调整宽高顺序。视觉分页结果未验证。
- **属性**：局部更新 `docProps/core.xml`；需要时补充内容类型和根关系。

## 9. 安全文件访问与统一保存

### 9.1 Workspace 边界

`OPENTOOL_WORKSPACE` 必填，启动时确定根目录句柄。路径只接受根内相对路径，拒绝绝对路径、空分段、`.`/`..`、NUL、反斜杠和冒号。Unix 路径逐级使用目录句柄和 `openat`/`O_NOFOLLOW`，输入拒绝符号链接、非普通文件和多硬链接。图片输入、另存为和备份同样受约束。Windows 后续已补充目录相对句柄实现，见 [Windows 适配说明](WINDOWS.zh-CN.md)；其他非 Unix 平台仍不支持。

### 9.2 不可信 DOCX 预算

当前硬上限：压缩 DOCX 64 MiB、解压总量 256 MiB、单 entry 32 MiB、entry 数 20,000；HTTP 请求体 1 MiB；PNG/JPEG 图片另限字节和像素。ZIP entry 路径穿越/绝对路径和重复文件名拒绝，实际解压流量按上限读取。尚无 XML 深度/压缩比上限或完整 ZIP 攻击回归套件。

XML 禁 DTD；内部关系目标必须解析到包内存在部件，外部关系不抓取并作为诊断返回。校验不自动拒绝所有签名、保护、IRM 或宏相关特性；这类文档的高级语义不保证。图片插入只接受通过尺寸/字节检查的 PNG/JPEG。

阻塞任务池并发上限 8；服务最多 16 个会话，总工作副本内存预算 512 MiB。默认监听 `127.0.0.1`；非 loopback 监听需要 API key。请求上限为 1 MiB。

### 9.3 保存流程

保存前检查工作副本并通过 `validate_basic`，然后压缩 OPC 部件到内存；在目标同目录创建不可预测临时文件、写入并 fsync。若请求备份则复制现存目标并 fsync。最后对 overwrite 使用 `renameat`，不覆盖使用 Linux `renameat2(RENAME_NOREPLACE)` 或 macOS `renameatx_np(RENAME_EXCL)` 原子提交，并同步父目录。原位保存使用文件哈希/长度/设备/inode 对比基线；另存为默认拒绝覆盖。备份和保存的路径同样受工作区约束。

当前不会从临时文件重新解包并校验，也没有幂等键或跨进程目标锁；目标替换后如父目录 fsync 失败会报告“已提交但同步失败”。文件系统没有通用的内容 compare-and-swap rename，基线检查仍无法消除所有外部竞争写入窗口。高安全场景应让服务独占工作目录。

## 10. 验证、测试与交付门禁

### 10.1 `word_validate` 的范围

分别报告 ZIP integrity、OPC 必要部件、内容类型、关系目标存在性、XML well-formed、基础 Word 元素约束、已知危险结构。关系解析基于所属部件的相对 URI，不硬编码 `word/document.xml`，允许合法的包内 `../` 关系在规范化后仍位于包内；ZIP entry 名本身则不允许逃逸。

默认不宣称完整 ECMA-376 XSD 验证或 Word 渲染合规。结果含 `validation_scope` 和 `not_checked`。合法但不支持编辑的结构是诊断/能力拒绝，不一概判作损坏。

### 10.2 正式验收套件

| 类别 | 必须验证 |
|---|---|
| 保真回归 | 需求中的 7 类基础样本；未知节点/属性/自定义部件、复杂关系、共享图片、多节、嵌套表格等扩展样本 |
| 内容编辑 | 单次/全部/批量，多个 Run、多个 `w:t`、中文/emoji/组合字符、XML 实体、空白、新行、重叠替换、匹配次数保护 |
| 定位/并发 | 旧 revision、路径变化、重复内容、错误会话、并行编辑、外部修改、保存重试 |
| 结构编辑 | 每个 action 有真实内容和结构断言；表格网格、图片关系、页眉继承、节属性、样式应用 |
| 文件安全 | 路径穿越、符号链接交换、硬链接、ZIP bomb、重复名、CRC/关系损坏、XML 深度/实体、非法图片、超额请求 |
| 故障注入 | 磁盘满、写失败、fsync/rename 失败、备份失败、保存中断；原目标不被截断，工作副本可重试 |
| 协议 | OpenTool 官方客户端调用三个端点；版本、描述 schema、函数名、成功/错误 envelope、鉴权、非法输入 |
| 平台 | Linux 主目标实际编译/运行；macOS、Windows CI 测试平台文件保存实现；Docker 无 Office 环境 |

保真断言不仅比较提取文本：逐部件检查摘要；被改部件检查未改节点与属性；图片比原始字节；关系构成可达图；表格比网格；页眉页脚比关联和继承；修改后重新打开读取目标结果。

首期补充经许可证允许的真实 DOCX 文件。保存后视觉打开可作为可选人工/CI 扩展，不作为运行依赖；没有执行的渲染检查在报告中明确列出。

### 10.3 完整项目目录（后续实现目标）

```text
Cargo.toml / Cargo.lock
src/
  main.rs  lib.rs  config.rs  error.rs
  protocol/       # OpenTool 1.0 adapter、SDK Tool 实现
  tools/          # 各 word_* 分发与参数
  session/        # revision、工作副本、资源管理
  document/       # index、locator、stories、feature guard
  opc/            # part store、content types、relationships
  edit/           # XML patches、text、paragraph、table、image 等
  fs/             # workspace、平台句柄、atomic save、backup
  validate/
  engines/        # office_oxide 适配
opentool/word.json
tests/fixtures/  tests/integration/  tests/security/
examples/        # 原始 OpenTool 请求、完整 Agent 编辑会话
scripts/build.sh  scripts/test.sh
Dockerfile  README.md  LICENSE  THIRD_PARTY_NOTICES
docs/            # 能力矩阵、协议约束、安全/保真边界
research/        # 本次验证与证据，不属于已完成 Server
```

生产依赖以 Rust 为主：`opentool-rust`、`axum/tokio`、`serde/serde_json`、`office_oxide`、`zip`、`quick-xml`、摘要/ID、平台文件系统和日志库。精确版本及 feature 在实现时锁定并核查许可证/安全公告；本次未执行完整依赖安全审计。禁用不需要的 Python/WASM/图片渲染 feature，避免拖入外部运行环境。

## 11. 首期能力边界

| 状态 | 范围 |
|---|---|
| 已实现并由合成 fixture 覆盖 | DOCX 创建/open/close、分页读取、定位搜索、跨 Run 替换、段落/标题、规则表格、PNG/JPEG 行内图片、局部样式、页面设置、核心属性、统一保存/另存/备份、基础 ZIP/OPC/XML 验证 |
| 明确编辑拒绝 | 含字段/修订/内容控件的目标段落；合并/嵌套/不规则表格结构编辑；不支持的图片格式；过期定位和 revision；目录范围外访问 |
| 未实现/不承诺 | 页眉页脚内容编辑；旧版 DOC 写入/转换；宏/受保护文档语义；Strict OOXML 或非 UTF-8 支持承诺；自动目录/域求值；Word 排版一致性；协作自动合并；正则/模糊搜索；完整 ECMA-376 XSD 校验 |

未修改的未知 OPC 部件会随包保存，但这不表示服务理解其语义。当前拒绝检查覆盖正在编辑的目标和特定操作条件，不能宣称已对所有复杂关系范围做完系统级 feature guard。工具说明与 README 不注册页眉页脚编辑；不支持的 action 不返回假成功。

## 12. 后续验证与重新选型条件

当前可执行项目已包含构建脚本、Dockerfile、OpenTool 工具定义、测试样本和示例。要提高生产可信度，下一阶段应完成：

1. Linux Docker build/run 和 Agent 客户端互操作测试；根据部署需求增加 Windows 文件句柄实现或继续保持不支持。
2. 添加真实许可样本、更多节/共享图片/未知扩展/合并表格和跨 Run 边界测试；不改变默认拒绝的复杂结构。
3. ZIP bomb、XML 深度、压缩比、重复关系、符号链接竞态及磁盘故障注入测试；确认资源上限和错误契约。
4. 若要求视觉验收，需在 CI 中引入可选渲染器对测试产物做 QA；运行服务仍可无 Office/LibreOffice。

只有当替代引擎在目标 Rust 工具链无补丁构建、支持普通多 Run 修改、保留未编辑复杂部件，并通过本项目保真回归集时，才考虑替换自有编辑层。替换不改变 OpenTool 协议、安全 workspace、定位冲突和原子保存边界。

OpenOOXML 重新成为主引擎的条件：选定稳定工具链无修补编译；不存在原生 ID 的普通文档可稳定定位编辑；多 Run 操作保留格式；所有要求的模型修改实际持久化；未经修改的未知结构和关系通过同一回归集。即使替换语义引擎，也保留 WorkspaceFs、会话、定位、原子保存和独立验证层。

## 13. 上游依据

- [OpenOOXML 官网](https://openooxml.org/) 与 [Rust API 指南](https://docs.betteroffice.dev/docs/rust)。官网能力声明只作为入口，结论来自源码和本地探针。
- [BetterOffice 源码](https://github.com/openooxml/betteroffice)，本次 main 快照 `b312d8c43924f7dd908ae697b4d1f9f639a0fb80`；发布包 VCS `4e982c3aea0065578604c3fe7727938533888f66`。
- [office_oxide 源码](https://github.com/yfedoseev/office_oxide)，本次 main `bcf02537f78bc054c83822897047bec8e4657b58`；发布包 VCS `5d183f4de990de254f32976bf952e548bcd25972`。
- [docx-rs 源码](https://github.com/bokuweb/docx-rs)，本次 main `ad7fede6a7f3b61a097c28d0c39dd04626e44701`；发布包 VCS `f04cf8b47a925b2b6fff850dcb75069aae89dab4`。
- [OpenTool 通信规范 1.0.0](https://github.com/opentool-hub/opentool-spec/blob/main/client-server-specification-en.md)。
- [OpenTool 描述规范 1.0.0 历史版](https://github.com/opentool-hub/opentool-spec/blob/8dea6b254aae459aac882043573558effe40c29a/opentool-specification-en.md)，[当前描述规范](https://github.com/opentool-hub/opentool-spec/blob/main/opentool-specification-en.md)。
- [OpenTool Rust SDK](https://github.com/opentool-hub/opentool-rust)，发布包序列化结果见本地 `probe.json`。

本次验证代码及输出不包含第三方整库源码；缓存目录被忽略。复现依赖固定版本的 crates.io 包及一个明确标注的研究用兼容补丁，见 `research/README.md`。
