# Word Server Windows x64 支持

从 0.1.1 开始支持 Windows x64。DOCX 编辑逻辑与 Unix 共用，运行时无需安装 Microsoft Office、LibreOffice、Python 或 Node.js。Windows x64 使用静态 CRT，避免依赖另行安装的 Visual C++ Redistributable。

## 适配内容

- 工作目录保留目录句柄；使用 `NtCreateFile` 按目录相对句柄逐级打开文件，禁止重解析，不采用“先检查完整路径、再按完整路径打开”的方式。
- 目录 junction、符号链接和其他 reparse point 均拒绝；输入和保存目标必须是磁盘普通文件且硬链接数为 1。
- 路径仍使用工作目录内的相对路径和 `/` 分隔符。拒绝盘符、UNC、设备路径、ADS 冒号、反斜杠、`..`、Windows 保留名称、尾随空格/点及非法字符。支持中文与非 BMP Unicode 文件名。
- 文件基线使用 SHA-256、长度、卷序列号和文件 ID，检测外部内容修改以及内容相同但身份不同的文件替换。大小写和 8.3 路径别名通过句柄身份比较，仍沿用原位保存的基线检查。
- 保存在目标同目录独占创建随机临时文件，写入并 `sync_all`，再通过 `NtSetInformationFile(FileRenameInformation)` 原子提交。未授权覆盖时，提交阶段也禁止覆盖后来出现的文件。失败时通过句柄清理临时文件；目标只读或被其他程序禁止删除共享时保存失败并保留原文件。
- 备份保存已经校验过的旧内容快照，避免再次按路径打开备份源。工作区边界同样适用于图片读取和另存为。

API 依据：[NtCreateFile](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntcreatefile)、[FILE_RENAME_INFORMATION](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information)。

## 构建、测试与打包

需要 Rust 1.88+、MSVC x64 工具链及 Windows SDK。打包脚本需要 Python 3；生成的 OTS 运行时不需要 Python。

```powershell
cargo test --locked --target x86_64-pc-windows-msvc
cargo build --release --locked --target x86_64-pc-windows-msvc
python scripts/package-windows-x64.py
```

安全回归测试会创建真实符号链接，运行测试的账号需具备相应权限，或启用 Windows Developer Mode。生产运行无需该权限。

默认生成 `local-opentool-server-word-0.1.1-windows-x64.ots`。归档包含 `Opentoolfile.json`、`build/opentool-server-word.exe`、空的 `build/workspace/` 和 `opentool/word.json`。清单明确声明 `windows/x64/native`，使用预构建可执行文件。可通过 `--binary <exe>` 打包交叉编译后已经在 Windows 验证的二进制，通过 `--output <ots>` 指定输出位置。

独立启动示例：

```powershell
New-Item -ItemType Directory -Force workspace | Out-Null
$env:OPENTOOL_WORKSPACE = "$PWD\workspace"
.\target\x86_64-pc-windows-msvc\release\opentool-server-word.exe
```

默认监听 `127.0.0.1:8741`，接受标准 OpenTool CLI host/port/tag/API key 参数。非回环监听仍必须设置 API key。

## 验证范围与限制

自动测试覆盖文件身份冲突、备份、Unicode 路径、硬链接、junction、符号链接、保留名称、ADS、只读/占用文件以及提交阶段拒绝覆盖；通用 DOCX 测试覆盖读取/编辑/保存、表格、图片、样式、页面、属性、定位版本冲突、七个样本的未修改 OPC 部件保留和 HTTP 协议/鉴权。

2026-10-30 验证结果：使用 Rust 1.90 在 macOS 交叉编译，最终 exe 在 Windows x64 主机原生执行，24 项测试全部通过（9 项库测试、2 项入口测试、13 项集成测试），另完成 13 次真实 HTTP 工具调用。OTS 解包后再次完成 13 次真实调用，以及默认工作目录、CLI host/port 和 API key 鉴权验证。PE 导入表仅含 Windows 系统 DLL。macOS 的 20 项回归测试、`cargo check --locked`、格式检查和 `git diff --check` 通过。0.1.1 完整发布验收另覆盖 macOS ARM64、Linux ARM64 和 Linux x64：三个 Unix 目标各 20 项测试及 13 次真实工具调用通过，OTS 入口、默认工作目录、CLI 参数和鉴权均验证通过。Linux ARM64 在容器中执行；Linux x64 在 ARM 主机上的仿真容器中执行，不等同于独立 x64 硬件验收。

Windows 不模拟 Unix 的目录 `fsync`，不承诺断电持久性。基线检查与原子提交之间仍存在外部写入窗口，与 Unix 当前设计一致；需要更强并发隔离时，应将工作目录交由服务独占。Word 渲染、视觉分页和完整 OOXML schema 验证不在本次适配范围。
