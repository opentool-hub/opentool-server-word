# OpenTool Server for Word

[English](README.md) | 简体中文

面向 AI Agent 的 DOCX OpenTool 1.0.0 服务。使用 Rust 实现，可读取、创建和局部编辑 DOCX；不依赖 Microsoft Office、LibreOffice 或其他 Office 程序。

已有 DOCX 以 OPC ZIP 部件为工作副本，编辑时只改支持的 XML 节点和关系；未改部件的解压后内容保持不变。新文档使用 `office_oxide 0.1.15` 的 `DocxWriter` 创建基础包。`office_oxide`、`docx-rs` 和 OpenOOXML 的选型实测及限制记录在 [技术方案](docs/TECHNICAL_PLAN.zh-CN.md) 和 [research](research/README.md)。

## 构建与运行

要求 Rust 1.88 或更新版本。

```sh
cargo build --release --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings

mkdir -p ./workspace
OPENTOOL_WORKSPACE="$PWD/workspace" ./target/release/opentool-server-word
```

独立运行时默认监听 `127.0.0.1:8741`。设置 `OPENTOOL_HOST`、`OPENTOOL_PORT` 可覆盖默认地址，也兼容 `OPENTOOL_SERVER_HOST`、`OPENTOOL_SERVER_PORT`。服务支持 OpenTool Rust SDK 的标准参数 `--opentoolServerHost`、`--opentoolServerPort`、`--opentoolServerTag` 和 `--opentoolServerApiKeys`；OpenTool 守护进程注入的参数优先于环境变量。API key 可从标准参数、`OPENTOOL_API_KEYS` 或 `OPENTOOL_API_KEY` 读取。设置密钥后，所有 `/opentool/*` 接口都要求 `Authorization: Bearer <key>`；监听非 loopback 地址时必须提供至少一个密钥。`/opentool/load` 与 `/opentool/version` 提供工具描述和当前服务标签。

Docker 示例：

```sh
docker build -t opentool-server-word .
docker run --rm \
  -e OPENTOOL_API_KEY='replace-with-a-secret' \
  -p 127.0.0.1:8741:8741 \
  -v "$PWD/workspace:/workspace" \
  opentool-server-word
```

Docker 容器以非 root 用户运行，建议只挂载专用工作目录。网络访问应限制在受信 Agent 所在网络。

构建 macOS ARM64 可执行文件及 `.ots` bundle：

```sh
./scripts/package-macos-arm64.sh
```

生成根目录下的 `local-opentool-server-word-0.1.3-macos-arm64.ots`。包结构遵循 OpenTool Server CLI 的本地 OTS 归档约定：`Opentoolfile.json`、`build/opentool-server-word` 和 `opentool/word.json`。运行清单包含 `OPENTOOL_WORKSPACE=./workspace`，并设置可执行文件权限。根目录的 [Opentoolfile](Opentoolfile) 是对应的构建/运行描述；`opentool/word.json` 是 OpenTool 工具定义。

## OpenTool 1.0.0

路由：

| 方法 | 路径 | 用途 |
|---|---|---|
| `GET` | `/opentool/version` | 返回服务版本 |
| `GET` | `/opentool/load` | 返回 OpenTool `1.0.0` 工具描述 |
| `POST` | `/opentool/call` | JSON-RPC 2.0 工具调用 |

OpenTool 1.0.0 函数名不允许点号，故逻辑名 `word.create` 在线上注册为 `word_create`。服务器复用 `opentool-rust` 的 `Tool` trait 和错误类型，并在 HTTP 边界适配 SDK 与 OpenTool 1.0.0 的 JSON-RPC envelope 差异。工具定义以运行时代码导出到 [`opentool/word.json`](opentool/word.json)，可用 `cargo run --example dump_tool_spec` 重新生成。

调用示例：

```sh
curl -s http://127.0.0.1:8741/opentool/call \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","method":"word_create","params":{"path":"agent-output.docx","title":"Agent document","author":"OpenTool Agent"},"id":"create-1"}'
```

通常工作流是 `word_open` 或 `word_create` → 使用返回的 `document_id` 和 `revision` 执行读取/编辑 → `word_save` → `word_close`。脏会话默认不能关闭；丢弃未保存内容须明确传 `discard: true`。编辑要求 `expected_revision`，返回的新 revision 会使旧定位失效。

## 工具能力

| 工具 | 已实现能力 |
|---|---|
| `word_create` | 创建 DOCX 工作副本，设置标题、作者及是否允许覆盖 |
| `word_open`, `word_close` | 编辑或只读打开；关闭时保护未保存更改 |
| `word_info`, `word_properties` | 文档属性、段落/表格/图片计数、标题大纲、页面分节和属性读写 |
| `word_read` | 文档、段落、标题章节或表格；JSON/Markdown；limit/offset/cursor 分页及大段落拆分 |
| `word_search` | 跨 Run 搜索，返回上下文、段落定位、Unicode 字符偏移和匹配长度 |
| `word_replace` | 单次、全部、批量或按搜索偏移替换指定命中；跨普通文本 Run 保留 Run 样式 |
| `word_paragraph`, `word_heading` | 插入、追加、更新、删除、移动段落；标题插入、更新级别、删除 |
| `word_table` | 创建/读取规则表格，设置单元格，插入/删除行列 |
| `word_image` | 检查图片、插入 PNG/JPEG 行内图片、删除图片实例 |
| `word_style` | 设置段落对齐、行距、段前段后以及文本字体、字号、粗体、斜体、颜色 |
| `word_page` | 按分节设置纸张尺寸、方向和页边距 |
| `word_save` | 原位覆盖或另存为，可选备份；原位保存会检查磁盘版本 |
| `word_validate` | ZIP CRC、必要 OPC 部件、XML 良构性和内部关系目标检查 |

工具完整参数以 `GET /opentool/load` 或 `opentool/word.json` 为准。

## 保真度与定位

- DOCX 没有可靠的全局段落/表格 ID。定位由 `document_id`、会话 `revision`、部件、元素类型/索引和元素内容 SHA-256 指纹组成。编辑前检查 revision 和指纹；过期或冲突时返回明确错误，不会猜测目标。
- `word_search` 返回的段落 locator、`offset` 和 `length` 可用于后续精确编辑：将 `offset` 作为 `word_replace.match_offset` 并传入同一 `find` 文本，只修改该命中。偏移按 Unicode 字符计数，适用于 emoji 等多字节字符。
- 未修改的 OPC 部件内容在保存后保持一致；修改正文时局部改写 `word/document.xml`。保存会重新打包 ZIP，因此不保证压缩字节、entry 顺序或中央目录字节不变。
- 替换仅穿过普通文本 Run；遇到域、制表符、换行等边界时不会跨越边界匹配。替换文本放入匹配起始 Run，未修改 Run 属性保持原样。
- 图片插入会增加媒体部件、关系和内容类型；插入校验文件签名、字节数和像素尺寸，不完整解码图像像素数据。删除只删除指定绘图实例，当前保留孤立媒体文件和关系，避免误删共享图片。
- 修改成功后递增整个会话 revision；Agent 应使用操作返回的新定位或重新读取。

## 明确限制

- 目前只支持 `.docx`，不支持旧版 `.doc` 写入、宏、受保护文档或签名文档语义。
- 复杂合并单元格、嵌套表格和不规则表格的结构编辑会拒绝。表格单元格更新要求目标格有一个可编辑的普通段落。
- 图片插入目前只接受 PNG/JPEG，并作为行内图片添加。浮动图形、SmartArt、图表、OLE、SVG、WMF/EMF 编辑不提供。
- 页眉/页脚部件会在既有文档保存中保留，但不提供页眉/页脚内容编辑工具。
- 样式工具设置目标段落中的本地格式，不编辑 `styles.xml` 样式定义、主题、编号、列表定义或字符样式继承。
- 修订/跟踪更改、域代码、内容控件等会影响目标范围的结构不支持编辑；不保证对全文的语义重新计算。
- `word_validate` 不是 ECMA-376 XSD 完整验证，也不进行 Word 渲染、视觉或分页验证。服务不依赖 Office/LibreOffice；版面、字体替代、目录页码可能随打开文档的应用改变。
- 文件系统安全支持 Linux/macOS 的 `openat`/`O_NOFOLLOW`，以及 Windows 的目录相对句柄、重解析点拒绝与基于句柄的原子重命名。Windows x64 构建打包方法和验证范围见 [Windows 适配说明](docs/WINDOWS.zh-CN.md)。其他平台仍明确返回不支持。

## 安全与资源上限

- `OPENTOOL_WORKSPACE` 可指定工作区目录；未设置时使用进程当前工作目录下的 `./workspace`（OTS 包将其放在 `build/workspace/`）。工具只接受工作区内相对路径，拒绝绝对路径、`..`、符号链接、非普通文件和多硬链接文件。
- 最大压缩输入/输出 64 MiB、总展开大小 256 MiB、单部件 32 MiB、ZIP 项 20,000 个；HTTP 请求体最大 1 MiB。图片输入上限和像素限制也会在插入时检查。
- 保存写入同目录临时文件、同步后原子替换；Unix 还会同步父目录，Windows 不承诺目录同步或断电持久性。原位保存对比文件哈希及文件身份以拒绝已发现的外部修改冲突。可请求创建备份。外部进程仍可能在基线检查与原子替换之间写入；高安全场景应由服务独占工作目录。
- 单进程最多 16 个打开会话，工作副本内存上限 512 MiB，后台阻塞工作并发上限 8。
- 非 loopback 监听强制要求 API key；API key 使用 Bearer header。

## 测试样本

`tests/fixtures/` 包含纯文本、多级标题、表格、图片、页眉页脚、复杂样式和跨 Run 七个 DOCX 样本，以及图片插入样本。集成测试检查未修改部件保留、跨 Run 替换、定位冲突、读写保存、分页、表格、图片、样式、页面设置和 OpenTool envelope。

```sh
cargo test --locked
```

详细验证结论和后续限制见 [技术方案](docs/TECHNICAL_PLAN.zh-CN.md)。
