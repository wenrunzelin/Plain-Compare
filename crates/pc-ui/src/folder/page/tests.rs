//! 比较页壳/数据模型单测（自 `compare.rs` 外移，E7）。

use super::{auto_name, sanitize_name, CompareDoc, PathProblem, Shell, Side};
use pc_core::command::ModuleKind;
use pc_core::integration::FileSystem;

/// 回车归谁：**查找框 / 地址框 / 都不是**。
///
/// 这条规则只能单测：焦点要真窗口，判据造不出来。它守的是一个真实故障——
/// 查找框开着、而且已经找到目标时，行号地址框里按回车跳到的是**下一个命中**，
/// 永远跳不到想去的行（2026-11-22 搭档实报）。根因就是"查找框抢回车"时不看焦点。
#[test]
fn enter_belongs_to_the_focused_input() {
    // 查找框拿着焦点：回车 = 下一处
    assert_eq!(Shell::enter_owner(true, false), Some("find"));
    // 地址框拿着焦点：**让位**，回车归地址框（跳转）
    assert_eq!(Shell::enter_owner(false, true), None);
    // 谁都没拿（焦点在正文里）：回车仍算"下一处"，与 B 的口径一致
    assert_eq!(Shell::enter_owner(false, false), Some("find"));
    // 两个都说自己拿着（理论上不可能）：以查找框为准——它在最上层
    assert_eq!(Shell::enter_owner(true, true), Some("find"));
}

/// 假文件系统：`d:` 前缀是目录，`f:` 前缀是文件，其余不存在。
struct FakeFs;

impl FileSystem for FakeFs {
    fn impl_name(&self) -> &'static str {
        "fake"
    }
    fn exists(&self, path: &str) -> bool {
        path.starts_with("d:") || path.starts_with("f:")
    }
    fn size(&self, path: &str) -> Option<u64> {
        if path.starts_with("f:big") {
            // 超过文本比较页单侧上限 1 字节 → 应被直接拒绝。
            Some(pc_core::text_rules::TEXT_LOAD_MAX_BYTES + 1)
        } else if path.starts_with("f:edge") {
            // 正好等于上限 → 仍可比较（边界只拒严格大于）。
            Some(pc_core::text_rules::TEXT_LOAD_MAX_BYTES)
        } else {
            path.starts_with("f:").then_some(10)
        }
    }
    fn list_names(&self, _path: &str) -> Vec<String> {
        Vec::new()
    }
    fn list_entries(&self, _dir: &str) -> Vec<pc_core::RawEntry> {
        // 这个假实现只服务于"路径校验"的几条单测，不需要子项。
        Vec::new()
    }
}

#[test]
fn first_batch_of_a_projection_replaces_the_old_rows() {
    // 回归：展开/折叠走的是"旧的 rows 还在 + 新投影第一批到达"。
    // 原来的 `push_rows` 按"rows 空不空"判追加还是替换，于是新表**接在旧表后面**，
    // 屏幕上就出现"16 行 + 一遍新表（系统工具 + 子项 + 兄弟）"，
    // 中间那段被跳过、兄弟项还被复制了一遍（搭档 2026-11-04 截图为证）。
    use crate::table::RowVM;
    let mut doc = CompareDoc::new(ModuleKind::Folder);
    doc.view.rows = std::sync::Arc::new((0..16).map(RowVM::dummy).collect());
    doc.push_rows((0..29).map(RowVM::dummy).collect(), true);
    assert_eq!(doc.rows.len(), 29, "第一批必须替掉旧表，而不是接在 16 行后面");
}

#[test]
fn later_batches_still_append() {
    // 十万行以上才会切批：第二批判 `first = false`，必须往后接。
    use crate::table::RowVM;
    let mut doc = CompareDoc::new(ModuleKind::Folder);
    doc.push_rows((0..10).map(RowVM::dummy).collect(), true);
    doc.push_rows((0..7).map(RowVM::dummy).collect(), false);
    assert_eq!(doc.rows.len(), 17, "后续批次要追加");
}

#[test]
fn empty_path_is_not_an_error_but_blocks_loading() {
    let doc = CompareDoc::new(ModuleKind::Folder);
    assert_eq!(doc.problem0, Some(PathProblem::Empty));
    assert!(!doc.loaded(), "两侧都空不能算就绪");
}

#[test]
fn missing_path_reports_missing() {
    let fs = FakeFs;
    // 假文件系统只认 `d:` / `f:` 前缀，别的一律"不存在"。
    assert_eq!(
        CompareDoc::side_problem(&fs, "gone"),
        Some(PathProblem::Missing)
    );
    assert_eq!(
        CompareDoc::side_problem(&fs, "x:nothing"),
        Some(PathProblem::Missing)
    );
}

#[test]
fn folder_page_accepts_two_files_but_not_a_mixed_pair() {
    // 四态里的第二态：两个文件（有一个不能当文本）也要能用文件夹比较页。
    let fs = FakeFs;
    let mut doc = CompareDoc::new(ModuleKind::Folder);
    doc.set_side(&fs, Side::Left, "f:a.bin");
    doc.set_side(&fs, Side::Right, "f:b.bin");
    assert!(doc.loaded(), "两个文件在文件夹页上应当可用");

    // 一目录一文件：说不清比什么，两侧都标出来。
    doc.set_side(&fs, Side::Right, "d:b");
    assert_eq!(doc.problem0, Some(PathProblem::WrongKind));
    assert_eq!(doc.problem1, Some(PathProblem::WrongKind));
}

/// 文本比较选了一个不像文本的文件：**红字提示，但照样能打开**。
///
/// 与启动落点同一份判据（那儿是"两个二进制文件 → 文件夹比较页"）：
/// 同一个文件换个入口进来，不能让用户得到两种相反的结论。
#[test]
fn text_page_warns_but_does_not_block_on_binary() {
    let mut doc = CompareDoc::new(ModuleKind::Text);
    // 假探针：只有 `.txt` 算文本，免得为了这句红字去磁盘上造文件。
    doc.text_probe = |p: &str| p.ends_with(".txt");

    doc.set_side(&FakeFs, Side::Left, "f:a.txt");
    doc.set_side(&FakeFs, Side::Right, "f:b.exe");
    assert_eq!(doc.problem0, None, "文本文件不该被标");
    assert_eq!(
        doc.problem1,
        Some(PathProblem::NotText),
        "二进制文件要标出来"
    );
    assert!(doc.loaded(), "只是提醒，不该拦住用户");
    assert_eq!(PathProblem::NotText.tag(), "not_text");

    // 两侧都不是文本 → 两侧都标。
    doc.set_side(&FakeFs, Side::Left, "f:c.exe");
    assert_eq!(doc.problem0, Some(PathProblem::NotText));
}

#[test]
fn text_page_requires_two_files() {
    let fs = FakeFs;
    let mut doc = CompareDoc::new(ModuleKind::Text);
    doc.set_side(&fs, Side::Left, "f:a.txt");
    doc.set_side(&fs, Side::Right, "f:b.txt");
    assert!(doc.loaded());
    // 文本页上给目录就是不合法。
    doc.set_side(&fs, Side::Right, "d:b");
    assert_eq!(doc.problem1, Some(PathProblem::WrongKind));
}

/// **PlainCompare 独有的 128 MB 上限**（V2 有分块，没有这条）：文本比较页单侧文件
/// 超过 `TEXT_LOAD_MAX_BYTES` 直接拒绝比较——不建文本页、不读盘；正好等于上限仍可比较。
#[test]
fn text_page_rejects_files_over_128mb() {
    let fs = FakeFs;
    let mut doc = CompareDoc::new(ModuleKind::Text);
    // 假探针：`.txt` 都算文本（大小与「像不像文本」是两条独立判断）。
    doc.text_probe = |p: &str| p.ends_with(".txt");
    doc.set_side(&fs, Side::Left, "f:big.txt");
    doc.set_side(&fs, Side::Right, "f:a.txt");
    assert_eq!(doc.problem0, Some(PathProblem::TooLarge), "超过 128 MB 直接拒绝");
    assert_eq!(doc.problem1, None, "另一侧正常");
    assert!(!doc.loaded(), "超限是拦路虎：不建文本页、不读盘");
    assert_eq!(PathProblem::TooLarge.tag(), "too_large");
    assert_eq!(
        PathProblem::TooLarge.key(ModuleKind::Text),
        "cmp.problem.too_large"
    );

    // 压线（正好 128 MB）仍可比较。
    doc.set_side(&fs, Side::Left, "f:edge.txt");
    assert_eq!(doc.problem0, None, "== 上限不算超");
    assert!(doc.loaded());

    // 超限的一侧不再被探成「不像文本」（TooLarge 不被 NotText 盖住）。
    doc.set_side(&fs, Side::Left, "f:big.exe");
    assert_eq!(doc.problem0, Some(PathProblem::TooLarge));
}

/// 上限是**文本比较页独有**的：文件夹比较页对同一批大文件照常可用（大文件哈希比较是允许的）。
#[test]
fn folder_page_has_no_128mb_limit() {
    let fs = FakeFs;
    let (l, r) = CompareDoc::problems_of(&fs, ModuleKind::Folder, "f:big.txt", "f:a.txt", |_| false);
    assert_eq!((l, r), (None, None));
}

#[test]
fn both_sides_ready_means_loaded() {
    let fs = FakeFs;
    let mut doc = CompareDoc::new(ModuleKind::Folder);
    doc.set_side(&fs, Side::Left, "d:left");
    assert!(!doc.loaded(), "只填一侧还不能载入");
    doc.set_side(&fs, Side::Right, "d:right");
    assert!(doc.loaded());
}

#[test]
fn side_paths_are_trimmed() {
    let fs = FakeFs;
    let mut doc = CompareDoc::new(ModuleKind::Folder);
    doc.set_side(&fs, Side::Left, "  d:left  ");
    assert_eq!(doc.path0, "d:left");
}

#[test]
fn default_name_is_the_left_folder_only() {
    // 旧栈特意纠正过：名字取**左侧最后一段**，不是"左 ⇄ 右"。
    assert_eq!(auto_name(r"D://work//Tools", r"E://backup//Other"), "Tools");
    assert_eq!(auto_name(r"D://a//b//", r"E://c"), "b");
    // 左侧还没选时退到右侧；两侧都空就空着（界面回退成类型名）。
    assert_eq!(auto_name("", r"E://c"), "c");
    assert_eq!(auto_name("", ""), "");
}

#[test]
fn sanitize_strips_control_and_path_characters() {
    assert_eq!(sanitize_name("a\u{0}b", "d:/x", "d:/y"), "ab");
    assert_eq!(sanitize_name("  a/b:c*?  ", "d:/x", "d:/y"), "abc");
    assert_eq!(sanitize_name("a   b", "d:/x", "d:/y"), "a b");
}

#[test]
fn sanitize_falls_back_when_everything_is_stripped() {
    // 全被清掉时**不许留空标签**：回落到自动名。
    assert_eq!(sanitize_name("///", "d:/left", "d:/right"), "left");
}

/// 地址框的"左/右"跟着显示顺序：交换后名字 0 显示在右，就要说"右"。
/// **行号不变**——落点跟着那一栏走，地址框说的是同一份数据。
#[test]
fn addr_label_follows_display_order() {
    assert!(Shell::addr_label_right(1, false), "名字 1 在右 → 右");
    assert!(!Shell::addr_label_right(0, false), "名字 0 在左 → 左");
    assert!(!Shell::addr_label_right(1, true), "交换后名字 1 显示在左 → 左");
    assert!(Shell::addr_label_right(0, true), "交换后名字 0 显示在右 → 右");
}
