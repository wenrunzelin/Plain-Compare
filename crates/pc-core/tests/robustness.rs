//! **健壮性/属性测试**（集成测试）。
//!
//! 没有引第三方 proptest：这里用一个确定性 LCG 造随机输入，
//! 覆盖"切行不丢字节、不 panic、边界不溢出"这几条。判据可复现、零依赖。

use pc_core::text::lines::{Eol, Lines};

/// 确定性线性同余（跑两遍结果一样，失败可复现）。
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 11
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn eol_str(e: Eol) -> &'static str {
    match e {
        Eol::Lf => "\n",
        Eol::CrLf => "\r\n",
        Eol::Cr => "\r",
        Eol::None => "",
    }
}

/// **切行往返**：`text + eol` 按行拼回来必须与输入逐字节相同。
///
/// 这条比"行数对不对"更硬：它同时守住"CR 不被当普通字符""CRLF 不被拆成两行"
/// "末行没有换行符"这三件事。
#[test]
fn split_round_trips_every_input() {
    let mut rng = Lcg(0x9E3779B97F4A7C15);
    let alphabet: Vec<char> = "a\r\n\u{feff}中😀 \t".chars().collect();
    for _case in 0..300 {
        let n = rng.below(60) as usize;
        let s: String = (0..n).map(|_| alphabet[rng.below(alphabet.len() as u64) as usize]).collect();
        let l = Lines::split(&s);
        if s.is_empty() {
            // **空文件 = 0 行**（不是"一行空串"）。视图要显示一行空行是视图的事。
            assert!(l.lines.is_empty(), "空输入不该造行");
            continue;
        }
        let back: String = l
            .lines
            .iter()
            .map(|x| format!("{}{}", x.text, eol_str(x.eol)))
            .collect();
        assert_eq!(back, s, "往返必须逐字节相同：{s:?}");
    }
}

/// 混排行尾 + BOM + 末行无换行：三类都要各归各的。
#[test]
fn mixed_eol_bom_and_missing_final_newline() {
    let s = "\u{feff}一\r\n二\n三\r四";
    let l = Lines::split(s);
    assert_eq!(l.lines.len(), 4, "CRLF/LF/CR 各算一次换行");
    assert!(l.lines[0].text.starts_with('\u{feff}'), "BOM 留在首行文本里（解码层负责剥）");
    assert_eq!(l.lines[0].eol, Eol::CrLf);
    assert_eq!(l.lines[1].eol, Eol::Lf);
    assert_eq!(l.lines[2].eol, Eol::Cr);
    assert_eq!(l.lines[3].eol, Eol::None, "末行没有换行符");
}

/// 边界：空输入是一行空、超长单行不 panic、全换行不 panic。
#[test]
fn edges_do_not_panic() {
    assert_eq!(Lines::split("").lines.len(), 0, "空文件 0 行");
    let huge = "x".repeat(1_000_000);
    assert_eq!(Lines::split(&huge).lines.len(), 1);
    assert!(Lines::split("\n\n\n").lines.len() >= 3);
    let cr_only = "\r\r\r";
    assert!(Lines::split(cr_only).lines.len() >= 3, "裸 CR 也是行分隔");
}
