//! Regression for the 20261209_b9d8df63 row-shift class: the stream->commit
//! seam. While a message streams, its rows live in the visual map's per-frame
//! tail; when it commits, `append_head` pushes the committed rows AFTER those
//! tail rows and the truncate seam keeps the first `committed_rows` of the
//! mix — the stale tail rows survive and the freshly built rows are cut away.
//! The committed line opens a block (a spacer row the tail render never
//! draws), so below the seam the map runs one row ahead of the cache the
//! screen paints: dragging over one bullet copied the NEXT bullet's same
//! columns while the highlight looked right — deterministic and permanent,
//! because idle frames never rebuild the map.
//!
//! protects: a copy taken after a streamed message commits returns exactly
//! the rows the drag highlighted. fails_when: the map's head still holds
//! tail-era rows — copy shifts to the next row's same columns (the incident
//! signature). no_claim: which rows the tail vs the committed render draw
//! (row content is renderer policy); only their seam alignment is at stake.

use super::super::*;
use crossterm::event::{MouseButton, MouseEventKind};
use phi_tui::lines::OutputLine;

const MSG: &str = r#"按 IP 定位到你在**河南郑州（经开区/郑东新区一带）**附近，当前天气如下：

## 当前实况
| 项目 | 数值 |
|---|---|
| 天气 | 烟霾（Smoky haze） |
| 温度 | 0°C（体感 -3°C） |
| 湿度 | 70% |
| 风 | 北风 6 km/h |
| 气压 | 1032 hPa（较高，空气较稳） |
| 可见度 | 10 km |
| 降水 | 0.0 mm |

## 今日（12/09）逐时
- 凌晨 0–6 点：多云转烟霾，1°C → -1°C
- 上午 9 点：烟霾，0°C，降水概率 7%
- 中午 12 点：烟霾，3°C
- 下午 15 点：烟霾，**4°C（今日最高）**
- 傍晚 18 点：烟霾，2°C
- 夜间 21 点：烟霾转轻雾，1°C

日出 07:21，日落 17:15。

## 未来三天
- **今天 12/09**：-1 ~ 4°C，无降水
- **明天 12/10**：-1 ~ 10°C，无降水（最暖）
- **后天 12/11**：0 ~ 4°C，无降水

## 出行建议
- **注意保暖**：体感 -3°C，昼夜温差大（凌晨 -1°C，午后 4°C），羽绒服+保暖内衣较合适，外套拉链随时可拉。
- **注意空气质量**：烟霾天气，敏感人群（呼吸道疾病、老人小孩）建议戴 N95/KN95 口罩，减少长时间户外剧烈运动。
- **无雨雪**：不用带伞，但路面可能结薄冰，骑车/开车注意防滑。

如果你在别的城市，告诉我城市名，我再查一次。"#;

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

#[test]
fn a_copy_after_the_stream_commit_seam_returns_the_highlighted_row() {
    let (width, height) = (200u16, 50u16);
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    app.transcript.push(OutputLine {
        spans: None,
        original: Some("今天天气怎么样".into()),
        detail: None,
        text: "今天天气怎么样".into(),
        kind: LineKind::User,
        tool_state: None,
        process: false,
    });
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    // The answer streams: its rows land in the map's per-frame tail.
    app.stream.push_text(MSG, None);
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    // Turn end: the flush commits the message — the seam under test.
    app.flush_pending();
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y, x) = row_of(&buf, width as usize, "注意保暖").expect("the bullet is painted");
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
    assert_eq!(copied, "注意保暖", "drag copy after the stream-commit seam");
}
