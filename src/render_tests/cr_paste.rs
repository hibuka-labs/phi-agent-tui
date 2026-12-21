//! Incident 20261221_4a22cd52: a CR-separated clipboard paste — macOS hands
//! out `\r` paragraphs — glued four paragraphs into one merged block ("布局
//! 不对 … 还是没有渲染"). The paragraphs must keep their row structure in the
//! composer AND in the echoed message.

use super::super::*;

/// The pasted message from the incident, verbatim (CR-separated, as
/// `session.log` recorded it).
const PASTE: &str = "如果你的测试项目告一段落，可能一两个月甚至更久都不会用到这台服务器，建议使用此模式。\r计费逻辑：将当前配置好的环境制作成自定义镜像（底层会生成快照），然后彻底释放 ECS 实例及关联的云盘。此时，计算资源和云盘费用全部停止计费，你只需要支付镜像所占用的快照存储费用110。\r优点：极致省钱。快照的存储单价远低于云盘的挂载单价，且彻底杜绝了忘记关机导致的持续扣费。\r缺点：下次使用时，需要花费几分钟时间通过镜像重新创建 ECS 实例，且需要重新分配公网 IP1。";

/// Glue runs the bug produced on screen (paragraph N's end butted against
/// paragraph N+1's head after the CR was dropped at paint).
const GLUE: &[&str] = &["此模式。计费逻辑", "费用110。优点", "持续扣费。缺点"];

/// Heads of the four paragraphs that must each be visible.
const HEADS: &[&str] = &["如果你的测试项目", "计费逻辑：", "优点：", "缺点："];

fn assert_paragraphs_on_screen(text: &str) {
    for head in HEADS {
        assert!(
            text.contains(head),
            "paragraph head {head} missing:\n{text}"
        );
    }
    for glue in GLUE {
        assert!(
            !text.contains(glue),
            "paragraphs glued at {glue} (CR break not rendered):\n{text}"
        );
    }
}

#[test]
fn cr_paste_keeps_paragraph_lines_in_the_composer() {
    let mut app = App::new();
    app.paste(PASTE);
    assert_eq!(
        app.composer.lines().len(),
        4,
        "CR paragraphs must split into 4 composer lines: {:?}",
        app.composer.lines()
    );
    let text = snapshot_text(&mut app, 120, 30);
    assert_paragraphs_on_screen(&text);
}

#[test]
fn cr_paste_echo_keeps_paragraph_rows_in_the_transcript() {
    let mut app = App::new();
    app.paste(PASTE);
    let submitted = app.composer.text();
    app.composer.clear();
    app.begin_user_turn(&submitted);
    let text = snapshot_text(&mut app, 120, 30);
    assert_paragraphs_on_screen(&text);
}
