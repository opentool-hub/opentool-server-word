# OpenTool Server for Word

English | [简体中文](README-zh_CN.md)

An OpenTool 1.0.0 service for AI agents to read, create, and make targeted edits to DOCX files. Implemented in Rust, it runs without Microsoft Office, LibreOffice, or other Office applications.

Existing DOCX files are handled as working copies of OPC ZIP parts. Edits change only supported XML nodes and relationships; the uncompressed contents of untouched parts remain unchanged. New documents use `DocxWriter` from `office_oxide 0.1.15` to create the base package. Evaluation results and limitations for `office_oxide`, `docx-rs`, and OpenOOXML are documented in the [technical plan (Chinese)](docs/TECHNICAL_PLAN.zh-CN.md) and [research notes (Chinese)](research/README.md).

## Build and run

Requires Rust 1.88 or later.

```sh
cargo build --release --locked
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings

mkdir -p ./workspace
OPENTOOL_WORKSPACE="$PWD/workspace" ./target/release/opentool-server-word
```

Standalone mode listens on `127.0.0.1:8741` by default. Override the address with `OPENTOOL_HOST` and `OPENTOOL_PORT`; `OPENTOOL_SERVER_HOST` and `OPENTOOL_SERVER_PORT` are also supported. The service accepts the standard OpenTool Rust SDK arguments `--opentoolServerHost`, `--opentoolServerPort`, `--opentoolServerTag`, and `--opentoolServerApiKeys`. Arguments injected by the OpenTool daemon take precedence over environment variables. API keys can be supplied through the standard argument, `OPENTOOL_API_KEYS`, or `OPENTOOL_API_KEY`. When keys are configured, all `/opentool/*` endpoints require `Authorization: Bearer <key>`. Listening on a non-loopback address requires at least one key. `/opentool/load` and `/opentool/version` expose the tool description and current server tag.

Docker example:

```sh
docker build -t opentool-server-word .
docker run --rm \
  -e OPENTOOL_API_KEY='replace-with-a-secret' \
  -p 127.0.0.1:8741:8741 \
  -v "$PWD/workspace:/workspace" \
  opentool-server-word
```

The container runs as a non-root user. Mount a dedicated workspace directory and restrict network access to the network used by trusted agents.

Build the macOS ARM64 executable and `.ots` bundle:

```sh
./scripts/package-macos-arm64.sh
```

This generates `local-opentool-server-word-0.1.3-macos-arm64.ots` in the project root. The package follows the OpenTool Server CLI convention for local OTS archives: `Opentoolfile.json`, `build/opentool-server-word`, and `opentool/word.json`. The runtime manifest includes `OPENTOOL_WORKSPACE=./workspace`, and executable permissions are set. The root [Opentoolfile](Opentoolfile) describes the corresponding build and run configuration; `opentool/word.json` contains the OpenTool definitions.

## OpenTool 1.0.0

Routes:

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/opentool/version` | Return the server version |
| `GET` | `/opentool/load` | Return the OpenTool `1.0.0` tool description |
| `POST` | `/opentool/call` | Invoke tools using JSON-RPC 2.0 |

OpenTool 1.0.0 function names cannot contain dots, so the logical name `word.create` is registered as `word_create` on the wire. The server reuses the `Tool` trait and error types from `opentool-rust`, adapting differences between the SDK and OpenTool 1.0.0 JSON-RPC envelopes at the HTTP boundary. Tool definitions are exported from runtime code to [`opentool/word.json`](opentool/word.json). Regenerate them with `cargo run --example dump_tool_spec`.

Example call:

```sh
curl -s http://127.0.0.1:8741/opentool/call \
  -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","method":"word_create","params":{"path":"agent-output.docx","title":"Agent document","author":"OpenTool Agent"},"id":"create-1"}'
```

A typical workflow is `word_open` or `word_create` → read or edit using the returned `document_id` and `revision` → `word_save` → `word_close`. Sessions with unsaved changes cannot be closed by default; explicitly pass `discard: true` to discard them. Edits require `expected_revision`, and the returned new revision invalidates old locators.

## Tool capabilities

| Tool | Implemented capabilities |
|---|---|
| `word_create` | Create a DOCX working copy; set the title, author, and overwrite policy |
| `word_open`, `word_close` | Open for editing or read-only access; protect unsaved changes when closing |
| `word_info`, `word_properties` | Document properties, paragraph/table/image counts, heading outline, page sections, and property reads and writes |
| `word_read` | Read documents, paragraphs, heading sections, or tables; JSON/Markdown output; limit/offset/cursor pagination and splitting of large paragraphs |
| `word_search` | Search across runs; return context, paragraph locators, Unicode character offsets, and match lengths |
| `word_replace` | Replace one, all, or batches of matches, or target a match by search offset; preserve run formatting across plain-text runs |
| `word_paragraph`, `word_heading` | Insert, append, update, delete, or move paragraphs; insert headings, change heading levels, or delete headings |
| `word_table` | Create/read regular tables, set cells, and insert/delete rows and columns |
| `word_image` | Inspect images, insert inline PNG/JPEG images, and delete image instances |
| `word_style` | Set paragraph alignment, line spacing, spacing before/after, and text font, size, bold, italic, and color |
| `word_page` | Set paper size, orientation, and margins by section |
| `word_save` | Overwrite in place or save as a new file, with optional backups; check the disk version before saving in place |
| `word_validate` | Check ZIP CRCs, required OPC parts, XML well-formedness, and internal relationship targets |

For the complete tool parameters, see `GET /opentool/load` or `opentool/word.json`.

## Fidelity and locators

- DOCX has no reliable global paragraph/table IDs. Locators combine `document_id`, session `revision`, part, element type/index, and a SHA-256 fingerprint of the element contents. Revisions and fingerprints are checked before editing. Stale or conflicting targets return explicit errors rather than guessing the target.
- The paragraph locator, `offset`, and `length` returned by `word_search` support precise subsequent edits. Pass `offset` as `word_replace.match_offset` with the same `find` text to change only that match. Offsets count Unicode characters and support multibyte characters such as emoji.
- Untouched OPC part contents remain identical after saving. Body edits rewrite only the affected portions of `word/document.xml`. Saving repackages the ZIP, so compressed bytes, entry order, and central directory bytes are not guaranteed to remain identical.
- Replacement spans only plain-text runs. Matches do not cross boundaries such as fields, tabs, or line breaks. Replacement text is placed in the run where the match starts, and untouched run properties are preserved.
- Inserting an image adds media parts, relationships, and content types. Insertion validates the file signature, byte count, and pixel dimensions without fully decoding pixel data. Deletion removes only the specified drawing instance. Orphaned media files and relationships are currently retained to avoid removing shared images.
- Successful edits increment the revision for the entire session. Agents should use the new locators returned by the operation or read the document again.

## Known limitations

- Only `.docx` is supported. Writing legacy `.doc` files and handling the semantics of macros, protected documents, or signed documents are not supported.
- Structural edits to tables with complex merged cells, nested tables, or irregular layouts are rejected. Updating a table cell requires the target cell to contain one editable plain paragraph.
- Image insertion currently accepts only PNG/JPEG and adds inline images. Editing floating shapes, SmartArt, charts, OLE, SVG, or WMF/EMF is not provided.
- Header/footer parts are preserved when saving existing documents, but tools for editing their contents are not provided.
- The style tool applies local formatting within the target paragraph. It does not edit `styles.xml` style definitions, themes, numbering, list definitions, or character style inheritance.
- Editing is unsupported when structures such as tracked changes, field codes, or content controls affect the target range. Semantic recalculation of the entire document is not guaranteed.
- `word_validate` does not perform complete ECMA-376 XSD validation, Word rendering, visual validation, or pagination validation. The service does not depend on Office/LibreOffice; layout, font substitution, and table-of-contents page numbers may vary with the application used to open the document.
- Filesystem security supports Linux/macOS with `openat`/`O_NOFOLLOW`, and Windows with directory-relative handles, reparse-point rejection and atomic handle-based renames. Windows x64 build/package instructions and verification scope are in [Windows support](docs/WINDOWS.zh-CN.md). Other platforms return an explicit unsupported error.

## Security and resource limits

- `OPENTOOL_WORKSPACE` sets the workspace directory. By default, it is `./workspace` under the process working directory (`build/workspace/` in the OTS package). Tools accept only workspace-relative paths and reject absolute paths, `..`, symbolic links, non-regular files, and files with multiple hard links.
- Compressed input/output is limited to 64 MiB, total expanded size to 256 MiB, each part to 32 MiB, and ZIP entries to 20,000. HTTP request bodies are limited to 1 MiB. Image input size and pixel limits are also checked during insertion.
- Saving writes a temporary file in the same directory, syncs it, and atomically replaces the target. Unix also syncs the parent directory; Windows does not claim directory-sync or power-loss durability guarantees. Saving in place compares the file hash and identity to reject detected external modification conflicts. Backups can be requested. An external process can still write between the baseline check and atomic replacement; deployments requiring stronger guarantees should give the service exclusive access to its workspace.
- Each process supports up to 16 open sessions, 512 MiB of working-copy memory, and 8 concurrent background blocking tasks.
- Listening on a non-loopback address requires an API key, supplied through the Bearer header.

## Test fixtures

`tests/fixtures/` contains seven DOCX fixtures covering plain text, multilevel headings, tables, images, headers/footers, complex styles, and text spanning runs, plus image insertion fixtures. Integration tests check preservation of untouched parts, replacement across runs, locator conflicts, reading/writing/saving, pagination, tables, images, styles, page settings, and OpenTool envelopes.

```sh
cargo test --locked
```

See the [technical plan (Chinese)](docs/TECHNICAL_PLAN.zh-CN.md) for detailed verification results and remaining limitations.
