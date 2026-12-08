//! Scratch repro for the 20261206_43abc773 copy incident: a precise drag or
//! double-click over "后端启动方式" in the real closing message must copy
//! exactly that phrase — the user got the NEXT wrapped row's text instead.

use super::super::*;
use crossterm::event::{MouseButton, MouseEventKind};
use phi_tui::lines::OutputLine;

const MSG: &str = r#"工程已启动，前后端都通了。

## 当前状态

| 服务 | 地址 | 状态 |
|---|---|---|
| 前端 Vite | http://localhost:3000 | 原本就在跑（PID 2552，昨天 19:35 启动） |
| 后端 Java | http://127.0.0.1:8081/api | **本次新起**（PID 43548，jar `data-analysis-1.0.0-SNAPSHOT.jar`） |
| FC | 云端 | `PIGEAR_FC_BACKEND=fc` → 走 `SdkFcInvoker`（阿里云云端 FC） |

前端没重启 —— 它本来就在跑，且 `.env.pigear-local` 改动 Vite 已自动重载过（日志有 "server restarted"），当前生效的 proxy target 是 `127.0.0.1:8081`，和后端对得上。

## 验证结果

- `POST /api/videos` → 200，返回真实数据（`11.25-1.rar`、`content_md5` 等都在），不是 mock
- `POST /api/stats/overview` → 200，清晰度直方图有数据
- `POST /api/videos/subs` → 200，子视频列表正常
- `/pigear/videos`、`/pigear/stats` 页面 → 200
- `npx tsc --noEmit` → 干净，无类型错误

## 两点说明

1. **后端启动方式**：`.env` 里 `PIGEAR_FC_BACKEND=fc`，我按你的要求走云端 FC，用 `set -a && source .env` 注入后启动 jar。日志里 `DotenvInitializer` 报「加载了 0 个环境变量」—— 它自己没读到，但我在 shell 里 source 的环境变量确实进了进程（`ps -E` 确认 `PIGEAR_FC_BACKEND=fc`、`FC_ACCESS_KEY_ID/SECRET` 均已设置），所以不影响。

2. **`.env` 里的 `PIGEAR_OSS_ENDPOINT=oss-cn-hangzhou.aliyuncs.com` 不带 `https://`**。代码里 `PigearOssProperties.resolvedEndpoint()` 会自动补 `https://`，所以安全——但注释里明确要求带协议头，两边不一致，建议后面把 `.env` 改成 `https://oss-cn-hangzhou.aliyuncs.com` 保持一致。

后端日志在 `pigsight-cloud/logs/backend-run.log`，前端在 `/private/tmp/vite-local.log`。"#;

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

/// The buffer row whose cells contain `needle`, as (y, x0).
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

fn incident_app() -> App {
    let mut app = App::new();
    for i in 0..200 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    push_line(&mut app, MSG);
    app
}

/// protects: a precise drag over the six wide chars of "后端启动方式" in the
/// real closing message copies exactly that phrase, at any pane geometry.
/// fails_when: the hit map or the copy source drifts off the clicked row —
/// the 20261206_43abc773 incident ("拷出来是下一行的内容"). no_claim: that
/// the on-screen cells match the map (the grid-desync class is outside this
/// pipeline and needs a live terminal to observe).
#[test]
fn repro_drag_copy_of_the_phrase() {
    for width in [80u16, 100, 120, 140, 160, 200] {
        for height in [30u16, 40, 50] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut app = incident_app();
            terminal.draw(|f| draw(f, &mut app)).unwrap();

            let buf = terminal.backend().buffer().clone();
            let Some((y, x)) = row_of(&buf, width as usize, "后端启动方式") else {
                continue; // phrase not visible at this geometry
            };
            // Precise drag over the six wide chars (12 cells).
            app.handle_mouse(
                MouseEventKind::Down(MouseButton::Left),
                x as u16,
                y as u16,
                width,
                height,
            );
            app.handle_mouse(
                MouseEventKind::Drag(MouseButton::Left),
                (x + 11) as u16,
                y as u16,
                width,
                height,
            );
            let copied = app.selection_text();
            assert_eq!(
                copied, "后端启动方式",
                "drag copy wrong at {width}x{height} (y={y}, x={x})"
            );
        }
    }
}

/// protects: a double-click on "后端启动方式" picks exactly the CJK run
/// under the cursor and copies it whole. fails_when: the word-run lands on a
/// different row's text (the incident's "下一行的内容"). no_claim: the drag
/// seam joins (the map is single-row here).
#[test]
fn repro_double_click_copy_of_the_phrase() {
    for width in [80u16, 100, 120, 140, 160, 200] {
        for height in [30u16, 40, 50] {
            let backend = TestBackend::new(width, height);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut app = incident_app();
            terminal.draw(|f| draw(f, &mut app)).unwrap();

            let buf = terminal.backend().buffer().clone();
            let Some((y, x)) = row_of(&buf, width as usize, "后端启动方式") else {
                continue;
            };
            app.handle_mouse(
                MouseEventKind::Down(MouseButton::Left),
                (x + 2) as u16,
                y as u16,
                width,
                height,
            );
            app.handle_mouse(
                MouseEventKind::Down(MouseButton::Left),
                (x + 2) as u16,
                y as u16,
                width,
                height,
            );
            let copied = app.selection_text();
            assert_eq!(
                copied, "后端启动方式",
                "double-click copy wrong at {width}x{height} (y={y}, x={x})"
            );
        }
    }
}
