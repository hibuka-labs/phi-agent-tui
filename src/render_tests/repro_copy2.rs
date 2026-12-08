//! Scratch repro #2: session 20261207_f6bb43d3 — selecting "质量门禁"
//! copied "单文件不" (the next bullet, same columns). Exact message replay.

use super::super::*;
use crossterm::event::{MouseButton, MouseEventKind};
use phi_tui::lines::OutputLine;

const MSG: &str = r#"# phimint 项目解读

**一句话**：一个用 Rust 写的终端 AI 编程 agent（类 Claude Code / Codex），单二进制、无 Node 依赖，核心卖点是"改完代码能告诉你哪里坏了，并且自己把测试跑到绿"。

## 1. 它是什么

- 产品定位：终端里的编码 teammate，不是聊天壳子。README 的主张是"读代码 → 改 → 编译 → 测试 → 直到绿"。
- 版本 `0.16.0`，MIT OR Apache-2.0，仓库 `hibuka-labs/phimint`。
- 性能指标（README 自报）：冷启动 42.8ms、首会话内存 27.7MB、二进制 75.5MB（下载 22.1MB）；1 核 1GB 服务器上冷启动 16.2ms，5 个并发任务峰值 240.7MB 不 OOM。
- 分发渠道齐全：install.sh / install.ps1 / brew / npm / cargo / Scoop / winget，`phimint update` 自更新（SHA-256 + minisign 签名校验）。

## 2. 架构：产品壳 + 家族库

这是项目最核心的设计决策（`docs/ARCHITECTURE.md`）——**phimint 只做产品壳，重活下沉到独立的 phi 家族 crate**：

```
phimint（本仓）        config / TUI 接线 / 审批交互 / 更新器 / banner / 系统提示词
phi-agent-tui          产品壳框架（app/render/handlers）
phi-tui                聊天式 TUI 组件（transcript/markdown/composer）
phi-agent              agent 运行时（编排/会话/流式/工具门面）
  ├ phi-kernel-tools   文件/shell/上下文轮转
  ├ code-intel         LSP / repo map / ripgrep / diagnostics
  └ agent-base/agent-works  运行时内核 + 多 agent 工具箱
phi-canvas / phi-tools / phi-ns*   能力包（画布/浏览器/桌面设备）
```

- `Cargo.toml` 提交的是**纯版本依赖**，本地联调靠未提交的 `[patch.crates-io]` 接 `../phi-agent`。
- 本仓只留"措辞、默认值、品牌、系统提示词"这类产品决策；机制一律进库。

代码规模：`src/` 下 130 个 Rust 文件，约 5.2 万行。

## 3. src/ 目录分工

| 目录 | 职责 |
|---|---|
| `agent/` | 装配层。`build.rs`（1000 行）用 `AgentBuilder` 把工具、中间件、审批、记忆、模型路由全装好；`prompt.rs` 是系统提示词；`gate.rs` 是"核验门"中间件；`subagents.rs` 管子 agent |
| `tools/` | 工具壳。`ripgrep`/`repomap`/`diagnostics`（拉取式上下文）、`verify`（跑构建拿真实 exit code）、`ask_user`、`web_fetch`、`browser`、`canvas`、`tool_register`（agent 给自己写工具） |
| `shell/` | TUI 接线：`wire.rs`（44KB）、`context_rotation.rs`（42KB）、`click_mailbox.rs`、`skills.rs`、`model_command.rs`、`canvas_host.rs` |
| `model/` | 模型层 19 个文件：配置解析、路由（scene→tier）、三档模型（main/lite/advanced）、fallback 链、doctor 探测、`/model` 选择器 |
| `approval/` | 审批门 + 档位切换（Shift+Tab）+ 外部工具的 approval ledger |
| `external/` | 五个配置面的合并：MCP connections、脚本工具、插件 registry |
| `update/` | 自更新：manifest 拉取、semver 比对、签名校验、镜像选择 |
| `session/` `ops/` `banner/` `tips/` `evals/` | 会话持久化、卸载/终端恢复、启动画面、提示、离线评分器 |

## 4. 几个设计得挺讲究的点

**Verify Gate（`src/agent/gate.rs`）** — 这是最有想法的一块。"宣称完成"必须有**新鲜的**绿证据：不是"verify 被调用过"，而是"有没有比最后一次改动更新的绿灯"（`EvidenceLedger::fresh_green`）。三条铁律：只拦截一次，之后降级成可见标记（区分"懒"和"试过但失败"）；判错永远偏向"继续拦"而不是"误判通过"；shell 写操作按**可能改文件**计（`sed -i`、`cat >`），只读命令不污染门。注释里明说这个门目前是 dormant（未注册），是"恢复规范"。

**三级模型路由**（`src/model/router.rs`）— 按 scene 映射到档位：主对话→main，子 agent/摘要/压缩/guard 判官→lite，架构→advanced。guard 判官被**钉死在 lite**，不跟随 `/model` 选择，省钱且行为稳定。

**审批双层**（`src/approval.rs`）— `ToolPolicy` 决定"要不要问"，`ApprovalHandler` 决定"允不允许"。外部工具（`mcp.`/`script.`/`plugin.` 前缀）不受 Shift+Tab 短路，走独立 ledger，且**fail-closed**。

**CodeAct（`code-exec` feature）** — 常驻 Python 会话跑链式操作，中间态不进对话，省 round-trip 和 token。编译期开关（`--no-default-features` 可整体裁掉），是唯一需要 Python 的功能。

**上下文轮转** — 超预算时压缩/notes/history/handoff，不是靠 LLM 摘要；record 落盘在磁盘上，所以关终端是 `--resume` 不是重来。

## 5. 工程纪律

- 质量门禁：`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`，CI 同口径。
- **单文件不超过 1000 行**（含测试），按职责拆分，不按数字硬切。
- `gates/` 三个"刀"：测试数棘轮（只增不减）、canary（门禁本身的存活证明）、layers（家族依赖方向不能反向）。
- `evals/` 10 个固定任务 × 3 个信号（任务断言 / 超预算率 / 禁用模式率），专门量"乱调工具率"。规则表在 `evals/rules.md`。
- `notes/` 目录（120 个文件）存设计决策——注释里大量引用 `notes/xxx-design.md` 的章节号，设计取舍的来龙去脉都能追溯。

## 6. 当前状态

- main 分支，最后提交 2026-12-06（"frame-log trio off by default; add sessions.py search tool"）。
- 工作区有 `Cargo.toml` / `Cargo.lock` 未提交改动。
- `TODOS.md` 里挂账的多是产品决策类问题（主题槽位、双逃生门文档、Esc 清草稿默认值），不是 bug。
- `src/agent/gate.rs` 标注 dormant（verify 门未注册），是已知的后续工作项。

**上手路径建议**：先读 `docs/ARCHITECTURE.md`（116 行，中文，讲分层和数据流），再读 `src/agent/prompt.rs` 的 `SYSTEM_PROMPT`（最能看出产品性格），再看 `src/agent/gate.rs` 的模块注释（工程思维的最佳样本）。"#;

fn push_line(app: &mut App, text: &str) {
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: text.into(),
        kind: LineKind::Normal,
        tool_state: None,
        process: false,
    });
}

fn row_of(buf: &Buffer, width: usize, needle: &str) -> Option<(usize, usize)> {
    for y in 0..buf.area.height as usize {
        let mut row = String::new();
        let mut col_of_byte: Vec<usize> = Vec::new();
        let mut x = 0usize;
        while x < width {
            let sym = buf.content()[y * width + x].symbol();
            for _ in 0..sym.len() {
                col_of_byte.push(x);
            }
            row.push_str(sym);
            x += sym.width().max(1);
        }
        if let Some(byte) = row.find(needle) {
            return Some((y, col_of_byte[byte]));
        }
    }
    None
}

#[test]
fn repro2_drag_copy_of_quality_gate() {
    for width in [120u16, 140, 160, 180, 188, 190, 192, 200, 210, 220, 240] {
        for height in [40u16, 50, 60] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut app = App::new();
            for i in 0..120 {
                push_line(&mut app, &format!("filler line {i}"));
            }
            push_line(&mut app, MSG);
            terminal.draw(|f| draw(f, &mut app)).unwrap();

            let buf = terminal.backend().buffer().clone();
            let Some((y, x)) = row_of(&buf, width as usize, "质量门禁") else {
                continue;
            };
            app.handle_mouse(
                MouseEventKind::Down(MouseButton::Left),
                x as u16,
                y as u16,
                width,
                height,
            );
            app.handle_mouse(
                MouseEventKind::Drag(MouseButton::Left),
                (x + 7) as u16,
                y as u16,
                width,
                height,
            );
            let copied = app.selection_text();
            assert_eq!(
                copied, "质量门禁",
                "drag copy wrong at {width}x{height} (y={y}, x={x})"
            );
        }
    }
}
