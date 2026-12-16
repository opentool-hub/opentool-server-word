# DOCX 引擎可行性验证

这是选型验证，不是完整 Word Server。Python 只用于生成/比较测试夹具，正式服务不依赖 Python。

## 固定依赖

`probe/Cargo.toml` 和 `Cargo.lock` 固定 crates.io 发布包：

- betteroffice-docx 0.5.1（Apache-2.0）
- office_oxide 0.1.15（MIT OR Apache-2.0）
- docx-rs 0.4.22（MIT），关闭默认 image feature，未修改图片字节
- opentool-rust 0.2.0（MIT）

OpenOOXML 原版在本次 rustc 1.95.0 上触发 E0658。`prepare.py` 下载并 SHA-256 校验 `betteroffice-docx-edit 0.5.1`，在私有缓存中应用一行等价运算补丁。`[patch.crates-io]` 显式引用该副本，不改全局 Cargo registry。其余候选发布包无源码修补。参见 [原版失败记录](results/openooxml-unmodified-build.txt)。

## 复现

需要 Rust/Cargo、Python >=3.12、初次运行可访问 crates.io。

```bash
bash research/run.sh
```

脚本使用调用者的网络/代理配置，不修改系统设置。若依赖已缓存，可用 cargo 的 `--offline --locked`。本机 Homebrew cargo 缺少动态库，验证时显式使用已安装 rustup stable 工具链中的 cargo/rustc，未修改系统安装。

## 输出

- [候选库调用结果](results/probe.json)
- [逐部件比较](results/comparison.json)
- [Rust 测试记录](results/test.log)
- [执行记录](results/run.log)
- [比较和断言记录](results/comparison.log)

`results/output/` 是可重新生成的 DOCX 输出，会在探针运行前清理其中生成的 `.docx`；该目录不应放用户文件，且已被 gitignore。`fixtures/` 是 14 个合成输入。生成脚本不依赖外部 Office 或 DOCX 库。

## 当前验证结果的含义

2026-12-15 使用 crates.io 发布的 `opentool-rust 0.2.0` 复测。SDK 能解析 JSON-RPC 2.0 请求，成功响应中的 `jsonrpc` 已改为 `"2.0"`，仍省略 `error` 字段。14 个 DOCX 样例的部件比较结果与此前一致。

5 项 Rust 原型测试通过，14 类文档分别检查读写和包结构。原型对域所在整部件保守拒绝，其余 13 类无编辑时原文件字节不变；实际替换仅改变 `word/document.xml`。

`compare.py` 既验证原型保留性，也明确记录候选库已观察到的限制；“脚本成功”不表示所有候选库都满足保真要求。`docx-rs` 的发布版域样本在保存中 panic，该异常被捕获记录，部分输出 XML 损坏；原版库不会因此被标注通过。主分支对照结果单列在 `results/main-snapshot/`，不要与发布版混用。

局部补丁模块仅为可行性原型：未实现生产安全预算、完整 URI/OPC 校验、所有 story、稳定定位、全部结构编辑、平台原子保存或完整协议 Server。未进行真实 Word 渲染验证。正式实现边界见 [技术方案](../docs/TECHNICAL_PLAN.zh-CN.md)。
