//! 会话日志归档：文件名规则 + 留存策略（纯规则，**不碰磁盘、不读时钟**）。
//!
//! ## 这里是"会话日志"不是"程序日志"
//!
//! 程序日志（`pc_platform::AppLog`）是给排障用的：英文、带级别、按天一个文件。
//! 会话日志是给用户看的**操作历史**：中文句子，一条会话一份，关掉就没了——
//! 只有**删除会话**时才把它写成归档文件，所以目录叫 `LogsOfDeletedSession`。
//!
//! 两者刻意不合并：把用户句子写进排障日志，会让排障日志变成"什么都往里塞"；
//! 而排障日志的按天分文件规则也不适合"一会话一文件"。
//!
//! ## 为什么规则放 core
//!
//! "留几天 / 留几份 / 先删谁"是**规则**，不是"怎么删文件"。规则放这里就能单测
//! （纯函数，输入文件列表与时间，输出该删的名单）；真正删文件归 `pc-platform`。
//!
//! ## 留存口径（搭档 2026-10-29 定，出处 `04-界面与交互设计.md` §日志留存）
//!
//! - **条数未达上限时，无论多少天都不清理**；
//! - 达到上限后**先裁最旧的**（压回上限），**再按天数清**；
//! - 天数 0 = 不按天数清，条数 0 = 不限条数。
//!
//! 这条口径看着别扭（"没满就不按天清"意味着 30 天规则只在满 2000 份后生效），
//! 但它是搭档的原话，不是从旧栈推的——旧栈只有单一维度（`LogKeepDays`）。

/// 归档目录名（exe 旁，与 `config` / `lang` 平级）。
pub const DIR_NAME: &str = "LogsOfDeletedSession";

/// 文件名里会话名那一截的上限（**字符数**，不是字节）。
///
/// 旧栈按字节截 60，中文会被砍成半个字（UTF-8 三字节一个字）。
/// 文件名是给人看的，宁可少几个字也不能出现乱码。
const NAME_MAX_CHARS: usize = 60;

/// 会话名 → 文件名安全形式。
///
/// 路径非法字符与控制符换成 `_`，压掉首尾空白；全空时回落 `session`
/// （否则会出现形如 `20261102-124530_.log` 的文件，看不出是谁）。
pub fn sanitize_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        let bad = ch.is_control() || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        out.push(if bad { '_' } else { ch });
        if out.chars().count() >= NAME_MAX_CHARS {
            break;
        }
    }
    if out.is_empty() {
        "session".to_string()
    } else {
        out
    }
}

/// 归档文件名：`20261102-124530_会话名.log`。
///
/// `stamp` 由调用方给（`yyyymmdd-hhmmss`）——core 不读时钟，测试也好写。
pub fn archive_file_name(stamp: &str, session_name: &str) -> String {
    format!("{stamp}_{}.log", sanitize_name(session_name))
}

/// 同一秒里删两条同名会话时的去重名：`<base>-2.log`、`-3`……
///
/// `n` 从 2 起（第一份不带后缀），与旧栈 `LogArchive.pas` 的编号习惯一致。
pub fn dedup_file_name(base_file_name: &str, n: u32) -> String {
    match base_file_name.strip_suffix(".log") {
        Some(stem) => format!("{stem}-{n}.log"),
        None => format!("{base_file_name}-{n}"),
    }
}

/// 一份已归档的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedFile {
    pub name: String,
    /// 修改时间（Unix 秒）。用**修改时间**而不是文件名里的日期：
    /// 用户可能把文件拷来拷去，文件名里的日期是"删除那一刻"，修改时间才是"最后一次动它"。
    pub modified: i64,
}

/// 一天的自然日序号（按本地时区）。
fn day_index(t: i64, tz_offset_secs: i32) -> i64 {
    (t + tz_offset_secs as i64).div_euclid(86_400)
}

/// 按留存口径算出**该删哪些**（返回文件名）。
///
/// - `keep_days` / `keep_count` 为 0 表示那一维不限制；
/// - 两个都是 0 → 一份都不删；
/// - 条数未达上限 → 一份都不删（哪怕很老）；
/// - 达到上限 → 先把最旧的裁到上限，再按天数删剩下的超期项。
pub fn pick_purge(
    files: &[ArchivedFile],
    keep_days: u32,
    keep_count: u32,
    now: i64,
    tz_offset_secs: i32,
) -> Vec<String> {
    if keep_days == 0 && keep_count == 0 {
        return Vec::new();
    }
    if keep_count > 0 && files.len() < keep_count as usize {
        // 条数没满：一天也不清（口径原文："条数未达上限时，无论多少天都不清理"）。
        return Vec::new();
    }

    // 从旧到新。同秒并列时按文件名再排一次，保证结果稳定（判据要能重跑）。
    let mut order: Vec<&ArchivedFile> = files.iter().collect();
    order.sort_by(|a, b| a.modified.cmp(&b.modified).then_with(|| a.name.cmp(&b.name)));

    let mut victims: Vec<String> = Vec::new();

    // 第一步：条数压回上限（裁最旧的那几份）。
    let drop_by_count = if keep_count == 0 {
        0
    } else {
        order.len().saturating_sub(keep_count as usize)
    };
    for f in order.iter().take(drop_by_count) {
        victims.push(f.name.clone());
    }

    // 第二步：剩下的按天数清。
    if keep_days > 0 {
        let today = day_index(now, tz_offset_secs);
        for f in order.iter().skip(drop_by_count) {
            // 留 N 天（含今天）：第 N 天及更早删。
            if today - day_index(f.modified, tz_offset_secs) >= keep_days as i64 {
                victims.push(f.name.clone());
            }
        }
    }

    victims
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(name: &str, modified: i64) -> ArchivedFile {
        ArchivedFile {
            name: name.to_string(),
            modified,
        }
    }

    const DAY: i64 = 86_400;

    #[test]
    fn sanitize_replaces_illegal_and_keeps_chinese() {
        assert_eq!(sanitize_name(r#"a\b/c:d*e?f"g<h>i|j"#), "a_b_c_d_e_f_g_h_i_j");
        // 中文不按字节截（旧栈按字节截 60，这里按字符数）。
        let long = "会".repeat(100);
        assert_eq!(sanitize_name(&long).chars().count(), NAME_MAX_CHARS);
        assert!(sanitize_name(&long).chars().all(|c| c == '会'));
    }

    #[test]
    fn sanitize_falls_back_when_empty() {
        assert_eq!(sanitize_name("   "), "session");
        assert_eq!(sanitize_name(""), "session");
    }

    #[test]
    fn archive_name_is_stamp_underscore_name() {
        assert_eq!(
            archive_file_name("20261102-124530", "报告 对比"),
            "20261102-124530_报告 对比.log"
        );
    }

    #[test]
    fn dedup_appends_index_before_extension() {
        assert_eq!(
            dedup_file_name("20261102-124530_a.log", 2),
            "20261102-124530_a-2.log"
        );
    }

    #[test]
    fn nothing_is_purged_when_both_limits_are_zero() {
        let files = [f("a.log", 0), f("b.log", 0)];
        assert!(pick_purge(&files, 0, 0, 100 * DAY, 0).is_empty());
    }

    #[test]
    fn nothing_is_purged_while_under_the_count_limit() {
        // 30 天前、30 份，上限 2000 份 → 一份都不清（口径原文）。
        let files: Vec<ArchivedFile> = (0..30).map(|i| f(&format!("{i}.log"), 0)).collect();
        assert!(pick_purge(&files, 30, 2000, 100 * DAY, 0).is_empty());
    }

    #[test]
    fn over_the_count_limit_drops_the_oldest_first() {
        // 5 份，上限 3 份 → 删最旧的 2 份。
        let files = [
            f("new.log", 10 * DAY),
            f("old.log", 1 * DAY),
            f("mid.log", 5 * DAY),
            f("older.log", 0),
            f("newest.log", 20 * DAY),
        ];
        let mut got = pick_purge(&files, 0, 3, 20 * DAY, 0);
        got.sort();
        assert_eq!(got, vec!["old.log", "older.log"]);
    }

    #[test]
    fn day_limit_drops_the_ones_past_the_window() {
        let files = [
            f("today.log", 100 * DAY),
            f("d29.log", 71 * DAY),
            f("d30.log", 70 * DAY),
        ];
        // 条数正好等于上限（不触发裁量），只看天数：留 30 天（含今天）→ 第 30 天那份删。
        // ⚠ 条数**小于**上限时天数规则不生效（口径原文），所以这里取等号。
        let got = pick_purge(&files, 30, 3, 100 * DAY, 0);
        assert_eq!(got, vec!["d30.log"]);
    }

    #[test]
    fn count_then_days_both_apply() {
        // 4 份，上限 2 份、留 5 天：先裁最旧两份，再看剩下两份有没有超期。
        let files = [
            f("a.log", 100 * DAY),
            f("b.log", 99 * DAY),
            f("c.log", 1 * DAY),
            f("d.log", 0),
        ];
        let mut got = pick_purge(&files, 5, 2, 100 * DAY, 0);
        got.sort();
        assert_eq!(got, vec!["c.log", "d.log"]);
    }

    #[test]
    fn timezone_shifts_the_day_boundary() {
        // 同一时刻在 UTC 与东八区可能落在不同自然日。留 2 天时，两种时区都该留下它。
        let just_now = 100 * DAY - 60; // UTC 上是第 99 天，东八区已是第 100 天
        let files = [f("x.log", just_now)];
        assert!(pick_purge(&files, 2, 0, 100 * DAY, 0).is_empty());
        assert!(pick_purge(&files, 2, 0, 100 * DAY, 8 * 3600).is_empty());
    }
}
