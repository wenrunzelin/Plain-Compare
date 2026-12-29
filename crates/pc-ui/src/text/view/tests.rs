
    use super::*;
    use pc_core::text::align::{align, AlignOptions};
    use pc_core::text::contract::InsertWhere;
    use std::sync::Arc;

    fn build(a: &[&str], b: &[&str]) -> Aligner {
        let l = Arc::new(pc_core::text::lines::Lines::split(&a.join("\n")));
        let r = Arc::new(pc_core::text::lines::Lines::split(&b.join("\n")));
        let g = align(&l.lines, &r.lines, &AlignOptions::default());
        Aligner::new([l, r], g)
    }

    /// E0：三个对外口齐；默认 want=300；焦点/提交空态。
    #[test]
    fn three_ports() {
        let mut vm = ViewManager::new();
        assert_eq!(vm.visible(), (0, 300));
        assert!(vm.focus().is_none());
        let mut a = build(&["a"], &["a"]);
        assert!(!vm.flush(&mut a));
    }

    /// E0/E1：刷新、滚动、want 全部走 window；rev 变才重取。
    #[test]
    fn refresh_and_scroll_through_manager() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        assert!(vm.refresh(&a, [None, None]));
        assert_eq!(vm.rows().len(), 3);
        assert!(!vm.refresh(&a, [None, None]));
        vm.set_want(&a, 2);
        assert_eq!(vm.rows().len(), 2);
        vm.set_want(&a, 9999);
        assert_eq!(vm.visible().1, 300);
        vm.scroll_to(&a, 99);
        assert_eq!((vm.base(), vm.rows().len()), (2, 1));
        vm.scroll_by(&a, -5);
        assert_eq!(vm.base(), 0);

        a.set_row(0, 0, "Z").unwrap();
        assert!(!vm.refresh(&a, [None, None]), "组内 rev 没变：等 mark_version");
        a.mark_version();
        assert!(vm.refresh(&a, [None, None]), "组关闭后 rev 变了才重取");
        assert_eq!(vm.cell(0, 0).unwrap().text, "Z");
    }

    /// E0：光标权威在总控，并同步给编辑器（`set_cursor`）。
    #[test]
    fn focus_is_owned_by_manager_and_synced_to_editor() {
        let mut vm = ViewManager::new();
        let f = Focus { row: 1, side: 0, col: 3 };
        vm.set_focus(Some(f));
        assert_eq!(vm.focus(), Some(f));
        assert_eq!(vm.editor_cursor(), Some(f), "编辑器拿到显示用光标");
        assert_eq!(vm.selection(), None);
        let s = Selection { side: 1, anchor: (0, 0), head: (2, 4) };
        assert!(!s.is_empty());
        vm.set_selection(Some(s));
        assert_eq!(vm.selection(), Some(s));
    }

    /// 光标恢复 1：普通改字后刷新，光标留在原格原列（列钳到新文本长）。
    #[test]
    fn caret_stays_on_edited_cell_after_refresh() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 9 }));
        a.set_row(1, 0, "BB").unwrap();
        a.mark_version();
        vm.refresh(&a, [None, None]);
        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.side), (1, 0), "行与栏保住");
        assert_eq!(f.col, 2, "列钳到新文本字节长");
        assert_eq!(vm.editor_cursor(), Some(f), "恢复后的光标同步进编辑器");
    }

    /// 光标恢复 2：插入"对面的行"→ 重配合并（4→3），光标跟着编辑格落到合并后的行。
    #[test]
    fn caret_follows_cell_across_realign_merge() {
        let mut a = build(&["a", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let i = a.insert_row(0, InsertWhere::After);
        a.set_row(i, 0, "b").unwrap();
        vm.set_focus(Some(Focus { row: i, side: 0, col: 1 }));
        a.mark_version();
        assert_eq!(a.count_rows(), 3, "重配后合并成 3 行");
        vm.refresh(&a, [None, None]);
        let f = vm.focus().expect("光标不能丢");
        let c = vm.cell(f.row, f.side).expect("光标格应在窗里");
        assert_eq!(c.text, "b", "落在被编辑的那一格上");
        assert_eq!(f.side, 0);
        assert_eq!(f.col, 1);
        assert_eq!(vm.editor_cursor(), Some(f));
    }

    /// 光标恢复 3：改了字并重配后，行下标若漂移也能按地址/文本找回（这里验证地址匹配分支）。
    #[test]
    fn caret_relocates_by_addr_not_only_index() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        // 光标在 row1（文件第 2 行 addr z=2）
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        let anchor = capture_anchor(&vm.window, vm.focus().unwrap());
        assert_eq!(anchor.addr.map(|x| x.z), Some(2));
        // 强行把窗下的行错开一位（模拟重配行下标漂）：直接调定位器
        let f = relocate_focus(&vm.window, &CaretAnchor { focus: Focus { row: 0, side: 0, col: 0 }, ..anchor.clone() });
        let f = f.unwrap();
        assert_eq!(f.row, 1, "按 addr 找回 z=2 所在的真实行，而不是旧下标 0");
    }

    /// 光标恢复 4：目标行被删 → 同下标行行首；删的是末行 → 末行行尾。
    #[test]
    fn caret_fallback_when_row_deleted() {
        // 三行删中间行：原 row1 没了，原 row2 顶到 row1 → 光标落"同下标行行首"。
        let mut a = build(&["aa", "bb", "cc"], &["aa", "bb", "cc"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 1 }));
        a.null_row(1, 0).unwrap();
        a.null_row(1, 1).unwrap();
        a.delete_row(1).unwrap();
        a.mark_version();
        vm.refresh(&a, [None, None]);
        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.col), (1, 0), "有同下标行 → 行首");

        // 末行被删：光标落到上一行行尾
        let mut b = build(&["aa"], &["aa"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        vm2.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
        b.null_row(0, 0).unwrap();
        b.null_row(0, 1).unwrap();
        b.delete_row(0).unwrap();
        b.mark_version();
        vm2.refresh(&b, [None, None]);
        assert!(vm2.focus().is_none(), "空表：光标清掉");
    }

    /// 导航点击 / 定位：把目标行带进窗，上留 3 行并落光标。
    #[test]
    fn goto_row_keeps_context_and_sets_focus() {
        let rows: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        let refs: Vec<&str> = rows.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.goto_row(&a, 12);
        assert_eq!(vm.base(), 9, "上留 3 行");
        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.col), (12, 0));
        vm.goto_row(&a, 1);
        assert_eq!(vm.base(), 0, "到顶就停");
        vm.goto_row(&a, 99);
        let f = vm.focus().unwrap();
        assert_eq!(f.row, 29, "越界钳到末行");
    }

    /// E1：三态 + 左右翻译从模块导出可用。
    #[test]
    fn display_helpers_exported() {
        assert_eq!(shown_left([1, 0]), 1);
        assert_eq!(screen_slot(0, [1, 0]), 1);
        assert_eq!(row_at_fraction(10, 0.5), 5);
        assert_eq!(row_at_fraction(10, 1.0), 9);
        assert_eq!(row_at_fraction(0, 0.5), 0);
        let _ = CellState::Missing;
        let _ = Addr { y: 1, z: 1 };
    }
    // ============================================================ E2：导航 / F7 / 状态栏 / 单行框

    /// E2：`bands()` **每 `rev` 至多取一次**（计数验证）；滚动不取；尺寸变/`rev` 变才再取；
    /// `F7` 不额外取；`invalidate`（换表/重载）后重取。
    #[test]
    fn bands_fetched_once_per_rev() {
        let mut a = build(&["a", "b", "c", "d", "e", "f"], &["a", "B", "c", "D", "e", "F"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav_fetches(), 1, "首次刷新取一次");
        assert_eq!(vm.nav().unwrap().total, 6);

        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav_fetches(), 1, "rev 没变不重取");
        vm.scroll_to(&a, 2);
        assert_eq!(vm.nav_fetches(), 1, "滚动不取 bands");
        vm.set_want(&a, 10);
        assert_eq!(vm.nav_fetches(), 1, "改 want 不取 bands");
        assert!(vm.f7(&a, true).is_some());
        assert_eq!(vm.nav_fetches(), 1, "F7 复用这一版，不额外取");

        vm.resize(&a, 400);
        assert_eq!(vm.nav_fetches(), 2, "窗口尺寸变 → 取一次");
        vm.resize(&a, 400);
        assert_eq!(vm.nav_fetches(), 2, "尺寸没变不再取");
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav_fetches(), 2, "刷新也不因尺寸重复取");

        a.set_row(0, 0, "Z").unwrap();
        a.mark_version();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav_fetches(), 3, "新 rev 取一次");

        vm.invalidate();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav_fetches(), 4, "作废（换表/重载）后重取");
    }

    /// E2：`F7` 能到达所有段并绕回（正向 + 反向）；没有差异段 → None。
    #[test]
    fn f7_visits_every_band_and_wraps() {
        // 差异行 1、4：两段 [1,2) 与 [4,5)（中间隔着相同行）。
        let a = build(&["a", "b", "c", "d", "e"], &["a", "B", "c", "d", "E"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.nav().unwrap().bands.len(), 2);

        // 从头按 F7：1 → 4 → 绕回 1。
        let (t1, w1) = vm.f7(&a, true).unwrap();
        assert_eq!((t1, w1), (1, false));
        assert_eq!(vm.focus().unwrap().row, 1, "F7 把光标也带到段首");
        assert_eq!(vm.base(), 0, "上留 3 行，到顶就停");
        let (t2, w2) = vm.f7(&a, true).unwrap();
        assert_eq!((t2, w2), (4, false));
        assert_eq!(vm.focus().unwrap().row, 4);
        let (t3, w3) = vm.f7(&a, true).unwrap();
        assert_eq!((t3, w3), (1, true), "到底绕回第一段");

        // Shift+F7（反向）：从 1 往前 → 绕回最后一段 4；再从 4 往前 → 1。
        vm.goto_row(&a, 1);
        let (b1, bw1) = vm.f7(&a, false).unwrap();
        assert_eq!((b1, bw1), (4, true), "第一段之前 → 绕到最后一段");
        let (b2, bw2) = vm.f7(&a, false).unwrap();
        assert_eq!((b2, bw2), (1, false));

        // 全同文件没有段：F7 无事发生。
        let same = build(&["a", "b"], &["a", "b"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&same, [None, None]);
        assert_eq!(vm2.f7(&same, true), None);
    }

    /// E2：导航条点击 → 对齐行下标 → 定位（上留 3 行，顶/底就停），光标落该行行首。
    #[test]
    fn click_nav_locates_row_with_context() {
        let rows: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        let refs: Vec<&str> = rows.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 2 }));

        let hit = vm.click_nav(&a, 0.5).unwrap();
        assert_eq!(hit, 15, "按比例换算成对齐行下标");
        assert_eq!(vm.focus().unwrap().row, 15);
        assert_eq!(vm.focus().unwrap().col, 0, "光标落行首");
        assert_eq!(vm.base(), 12, "上留 3 行");
        assert!(vm.row(15).is_some(), "目标行在窗里");

        assert_eq!(vm.click_nav(&a, 0.0), Some(0));
        assert_eq!(vm.base(), 0, "到顶就停");
        assert_eq!(vm.click_nav(&a, 1.0), Some(29));
        assert_eq!(vm.focus().unwrap().row, 29);
        assert_eq!(vm.base(), 26, "到底：上留 3 行，下不外扩");

        let empty = build(&[], &[]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&empty, [None, None]);
        assert_eq!(vm2.click_nav(&empty, 0.5), None, "空表点击无事");
    }

    /// E2：状态栏数字与显示左右一致；交换左右后 `left_only/right_only` 对调（数据不动）。
    #[test]
    fn status_bar_follows_shown_left_right() {
        // 5 行：0/1 两行仅第 0 栏（同段 class 1）、2 相同（断段）、3 仅第 1 栏（class 2）、4 相同。
        let mut a = build(&["a", "b", "c", "d", "e"], &["a", "b", "c", "d", "e"]);
        a.null_row(0, 1).unwrap();
        a.null_row(1, 1).unwrap();
        a.null_row(3, 0).unwrap();
        let mut vm = ViewManager::new();
        vm.invalidate();
        vm.refresh(&a, [None, None]);

        let sb = vm.status().unwrap().clone();
        assert_eq!(sb.total, 5);
        assert_eq!((sb.changed, sb.diff, sb.same), (0, 3, 2));
        assert_eq!((sb.left_only, sb.right_only), (2, 1), "名字 0 在屏幕左：左独有 2、右独有 1");
        assert_eq!(sb.groups, 2, "两段（仅 0 一段、仅 1 一段）");
        assert_eq!(vm.nav().unwrap().bands.len(), 2, "段数与导航同源");
        assert_eq!(vm.nav().unwrap().class_at(0), Some(1), "仅第 0 栏 → class 1");
        assert_eq!(vm.nav().unwrap().class_at(1), Some(1), "同一段内同类");
        assert_eq!(vm.nav().unwrap().class_at(2), None, "相同行不在段里");
        assert_eq!(vm.nav().unwrap().class_at(3), Some(2), "仅第 1 栏 → class 2");

        // 交换左右：显示左半变成名字 1 → 状态栏左右独有对调；数据/窗不动。
        let rows_before = vm.rows().to_vec();
        vm.swap_sides(&a);
        assert_eq!(vm.shown(), [1, 0]);
        assert_eq!(screen_slot(0, vm.shown()), 1, "名字 0 现在显示在屏幕右半");
        let sb2 = vm.status().unwrap().clone();
        assert_eq!((sb2.left_only, sb2.right_only), (1, 2), "按显示换算");
        assert_eq!(sb2.total, sb.total);
        assert_eq!(sb2.groups, sb.groups);
        assert_eq!(vm.rows(), rows_before.as_slice(), "交换不动数据");

        vm.swap_sides(&a);
        assert_eq!(vm.shown(), [0, 1]);
        assert_eq!(vm.status().unwrap().left_only, 2, "再换回去");
    }

    /// E2：状态栏带两侧文件事实（走 `FileManager` 的窄问句/事实快照，不是自己猜）。
    #[test]
    fn status_bar_carries_file_facts() {
        use pc_platform::file_manager::FileManager;
        let a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let f0 = FileManager::from_parts("left.txt", "a\nb\nc\n");
        let mut vm = ViewManager::new();
        vm.refresh(&a, [Some(&f0), None]);
        let sb = vm.status().unwrap();
        assert!(sb.files[0].present);
        assert!(!sb.files[0].readonly);
        assert_eq!(sb.files[0].lines, 3);
        assert_eq!(sb.files[0].bytes, f0.bytes() as u64);
        assert_eq!(sb.files[0].dominant_eol, pc_core::eol::Eol::Lf);
        assert!(!sb.files[0].mixed_eol, "只有一种行尾不算混合");
        assert!(!sb.files[1].present, "没给第 1 栏 → 空事实");

        // 交换左右：文件事实也按显示排（左半变成名字 1）。
        let f1 = FileManager::from_parts("right.txt", "x\ny");
        vm.refresh(&a, [Some(&f0), Some(&f1)]);
        vm.swap_sides(&a);
        let sb2 = vm.status().unwrap();
        assert_eq!(sb2.files[0].lines, 2, "屏幕左半现在是 right.txt");
        assert_eq!(sb2.files[1].lines, 3);
    }

    /// E2：`minor`（次要差异）导航条不表示，但主窗口行内标记与单行框要看得见。
    #[test]
    fn minor_not_in_nav_but_visible_inline_and_inspect() {
        let opt = AlignOptions {
            ignore_whitespace: true,
            ..Default::default()
        };
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]).with_rules(opt);
        a.set_row(1, 0, "b  b").unwrap();
        a.set_row(1, 1, "b b").unwrap();
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.status().unwrap().minor, 1, "状态栏要报次要差异");

        // 导航条：不出段。
        assert!(vm.nav().unwrap().bands.is_empty(), "minor-only 不单独成段");
        assert_eq!(vm.nav().unwrap().class_at(1), None, "导航条上看不见它");
        // 主窗口：行内标记在。
        assert!(row_is_minor(vm.row(1).unwrap()), "主窗口能看见次要差异标记");
        assert_eq!(vm.kind(1), Some(Kind::Changed));
        // 单行框：两栏都标 minor。
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        let ir = vm.inspect(&a).unwrap();
        let l = ir.left.as_ref().unwrap();
        assert_eq!(l.text, "b  b");
        assert!(l.minor, "单行框必须标出次要差异");
        assert!(ir.right.as_ref().unwrap().minor);
    }

    /// E2：单行框与当前行一一对应（文本/行内区间/行号/左右按 `shown`；缺行 None；无焦点 None）。
    #[test]
    fn inspect_mirrors_focused_row() {
        let a = build(&["a", "b", "c"], &["a", "B", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(vm.inspect(&a).is_none(), "没焦点 → 不出单行框");

        vm.set_focus(Some(Focus { row: 1, side: 0, col: 1 }));
        let ir = vm.inspect(&a).unwrap();
        assert_eq!(ir.row, 1);
        assert_eq!(ir.kind, Kind::Changed);
        let l = ir.left.as_ref().unwrap();
        assert_eq!((l.side, l.shown, l.no), (0, 0, Some(2)));
        assert_eq!(l.text, "b");
        assert!(!l.spans.is_empty(), "改过的行带行内差异区间");
        let r = ir.right.as_ref().unwrap();
        assert_eq!((r.side, r.shown), (1, 1));
        assert_eq!(r.text, "B");
        assert_eq!(ir.named(1).unwrap().text, "B", "按栏名取");

        // 交换左右后左右对调（数据仍按栏名）。
        vm.swap_sides(&a);
        let ir2 = vm.inspect(&a).unwrap();
        assert_eq!(ir2.left.as_ref().unwrap().side, 1);
        assert_eq!(ir2.right.as_ref().unwrap().side, 0);

        // 缺行一侧：单行框里那一侧是 None。
        let b = build(&["a", "x", "b"], &["a", "b"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        let only0 = (0..vm2.rows().len())
            .find(|&r| vm2.kind(r) == Some(Kind::Only0))
            .unwrap();
        vm2.set_focus(Some(Focus { row: only0, side: 0, col: 0 }));
        let ir3 = vm2.inspect(&b).unwrap();
        let rr = ir3.right.as_ref().unwrap();
        assert!(!rr.present, "缺行那侧单行框在（画斜纹），不是隐藏");
        assert_eq!(rr.text, "");
        assert_eq!(rr.no, None);
        assert!(ir3.left.as_ref().unwrap().present);
        assert_eq!(ir3.left.as_ref().unwrap().text, "x");

        // 焦点行滚出窗：仍能单行取到（不要求整窗都在）。
        vm.goto_row(&a, 0);
        assert_eq!(vm.inspect(&a).unwrap().row, 0);
    }

    /// E2：导航条配色只给**角色**，且角色由**控制器门面**给（视图不发明颜色、不读配置）。
    #[test]
    fn nav_colors_are_roles_from_controller() {
        use pc_core::theme::{NavRoles, Role};
        let roles = NavRoles::builtin();
        let mut vm = ViewManager::new();
        assert_eq!(vm.nav_roles(), roles, "默认是控制器给的那份内置角色表");
        assert_eq!(band_role(0, &roles), Role::NavChanged);
        assert_eq!(band_role(1, &roles), Role::NavLeftOnly);
        assert_eq!(band_role(2, &roles), Role::NavRightOnly);
        assert_eq!(band_role(9, &roles), Role::NavChanged, "未知类别归改动色");
        assert_eq!(roles.bg, Role::SurfaceRaised);
        assert_eq!(roles.lane, Role::ZebraBand);
        assert_eq!(roles.current_frame, Role::FocusRing);
        assert_eq!(roles.thumb_frame, Role::TextSecondary);

        // 控制器换一套角色（换皮肤/配置）→ 视图跟着用，不写死。
        let custom = NavRoles {
            changed: Role::Warn,
            left_only: Role::TextAdded,
            right_only: Role::TextRemoved,
            ..roles
        };
        vm.set_nav_roles(custom);
        assert_eq!(band_role(0, &vm.nav_roles()), Role::Warn);
        assert_eq!(band_role(1, &vm.nav_roles()), Role::TextAdded);
        assert_eq!(band_role(2, &vm.nav_roles()), Role::TextRemoved);

        // 对齐侧给的是 class，不是颜色：改过段走 0。
        let a = build(&["a", "b", "c"], &["a", "B", "c"]);
        let bs = a.bands();
        assert_eq!(band_role(bs[0].class, &vm.nav_roles()), Role::Warn);
    }

    /// 2026-12-16：单行框里点缺行那侧并输入 → 行内缓冲转正、落表后该格有内容。
    #[test]
    fn missing_side_gets_text_and_turns_present() {
        let mut b = build(&["a", "x", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&b, [None, None]);
        let only0 = (0..vm.rows().len())
            .find(|&r| vm.kind(r) == Some(Kind::Only0))
            .unwrap();
        vm.set_focus(Some(Focus { row: only0, side: 1, col: 0 }));
        let ir = vm.inspect(&b).unwrap();
        assert!(!ir.named(1).unwrap().present, "先缺行");
        assert_eq!(ir.named(1).unwrap().caret, Some(0), "缺行侧也能落光标");
        assert!(vm.type_text(&mut b, "Y"), "缺行侧可以输入");
        let ir = vm.inspect(&b).unwrap();
        let s = ir.named(1).unwrap();
        assert!(s.present, "输入后单行框立刻转正（不再斜纹）");
        assert_eq!(s.text, "Y");
        assert_eq!(s.caret, Some(1));
        vm.flush(&mut b);
        assert_eq!(vm.cell(only0, 1).unwrap().text, "Y", "落表后该格有内容");
        assert_eq!(vm.kind(only0), Some(Kind::Changed), "缺行转成改过");
    }

    /// 2026-12-16：主窗口行内缓冲改字，未落表前单行框（inspect）必须立刻看到缓冲文本与光标列。
    #[test]
    fn inspect_follows_inline_buffer_before_commit() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 1 }));
        assert!(vm.type_text(&mut a, "X"), "键入进行内缓冲");
        assert!(vm.inline().is_some(), "还没落表");
        assert_eq!(vm.cell(1, 0).unwrap().text, "b", "表里仍是旧文本");
        let ins = vm.inspect(&a).unwrap();
        let s = ins.named(0).unwrap();
        assert_eq!(s.text, "bX", "单行框立刻反映缓冲文本");
        assert_eq!(s.caret, Some(2), "光标列也跟着缓冲走");
        assert!(ins.named(1).unwrap().caret.is_none(), "另一侧无光标");
        // 落表后同样保持
        vm.flush(&mut a);
        assert_eq!(vm.inspect(&a).unwrap().named(0).unwrap().text, "bX");
    }

    /// 2026-12-16：右键菜单动作（视图层）——删除选区/整行清空、粘贴替换选区、清空选中行、行号槽置缺。
    #[test]
    fn ctx_menu_actions_on_selection_and_rows() {
        let mut a = build(&["alpha", "beta", "gamma", "delta"], &["alpha", "beta", "gamma", "delta"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);

        // 无选区点正文：删除 = 把落点行清成空行（行还在、地址还在）。
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        assert!(vm.ctx_delete_selection_or_row(&mut a, 1, 0));
        assert_eq!(vm.cell(1, 0).unwrap().text, "");
        assert!(vm.cell(1, 0).unwrap().addr.is_some(), "设为空行不是缺行");
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(1, 0).unwrap().text, "beta");

        // 单行选区：删除选区只删选中的几个字节。
        assert!(vm.set_selection_range(&mut a, 0, (1, 1), (1, 3)));
        assert!(vm.ctx_delete_selection_or_row(&mut a, 1, 0));
        assert_eq!(vm.cell(1, 0).unwrap().text, "ba");
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(1, 0).unwrap().text, "beta");

        // 同侧选区可点中保留（右键落选区）；跨行：首行前缀 + 尾行后缀**合并成一行**，
        // 中间被覆盖的行本侧**置缺行**（不是留空行）。
        assert!(vm.set_selection_range(&mut a, 0, (0, 2), (2, 2)));
        assert_eq!(vm.ctx_rows(1, 0), (0, 2));
        assert_eq!(vm.ctx_rows(3, 0), (3, 3), "选区外的行只作用自己");
        assert!(vm.ctx_delete_selection_or_row(&mut a, 1, 0));
        // 段重配会把合并后的行配到别的下标：按文本找它（原先第 0 行 alpha 的地址仍在）。
        let rows: Vec<(Option<String>, Option<String>)> = (0..a.count_rows())
            .map(|r| {
                (
                    vm.cell(r, 0).map(|c| c.text.clone()),
                    vm.cell(r, 1).map(|c| c.text.clone()),
                )
            })
            .collect();
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[2],
            (Some("almma".into()), Some("gamma".into())),
            "首行前缀 + 尾行后缀合并为一行"
        );
        assert_eq!(rows[0], (None, Some("alpha".into())), "被覆盖行本侧置缺行，对侧还在");
        assert_eq!(rows[1], (None, Some("beta".into())), "被覆盖行本侧置缺行，不是空行");
        assert_eq!(
            rows[3],
            (Some("delta".into()), Some("delta".into())),
            "选区外不受影响"
        );
        assert_eq!(vm.focus().map(|f| (f.row, f.col)), Some((2, 2)), "光标锚在合并行上");
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "alpha");
        assert_eq!(vm.cell(1, 0).unwrap().text, "beta");
        assert_eq!(vm.cell(2, 0).unwrap().text, "gamma");

        // 粘贴替换选区：选中 "et" 粘 "ZZ" → "bZZa"（选区内容被替换）。
        assert!(vm.set_selection_range(&mut a, 0, (1, 1), (1, 3)));
        assert!(vm.ctx_paste(&mut a, "ZZ"));
        assert_eq!(vm.cell(1, 0).unwrap().text, "bZZa");

        // 清空选中行 → 多行变空白行（行还在）。
        let mut vm2 = ViewManager::new();
        vm2.refresh(&a, [None, None]);
        assert!(vm2.set_selection_range(&mut a, 0, (0, 0), (1, 4)));
        assert!(vm2.ctx_clear_rows(&mut a, 0, 0));
        assert_eq!(vm2.cell(0, 0).map(|c| c.text.as_str()), Some(""));
        assert_eq!(vm2.cell(1, 0).map(|c| c.text.as_str()), Some(""));
        assert_eq!(vm2.cell(2, 0).map(|c| c.text.as_str()), Some("gamma"), "选区外不动");
        assert!(vm2.undo(&mut a));

        // 行号槽：选中 0..2 行 → 删除这一行（该侧没有这一行）= 设为缺行；
        // 对侧也缺的同组删行；撤销能整组恢复。
        let mut b = build(&["a", "x", "y", "b"], &["a", "b"]);
        let mut vm3 = ViewManager::new();
        vm3.refresh(&b, [None, None]);
        let only0: Vec<usize> = (0..vm3.rows().len())
            .filter(|&r| vm3.kind(r) == Some(Kind::Only0))
            .collect();
        assert_eq!(only0.len(), 2, "x/y 两行仅第 0 栏");
        // 选中这两行（右键落点在第一行选区里 → 作用于整段选区）。
        assert!(vm3.set_selection_range(&mut b, 0, (only0[0], 0), (only0[1], 1)));
        assert_eq!(vm3.ctx_rows(only0[0], 0), (only0[0], only0[1]));
        assert!(vm3.ctx_clear_side_rows(&mut b, only0[0], 0));
        assert_eq!(b.count_rows(), 2, "两行都双缺 → 同组删掉");
        assert!(vm3.undo(&mut b));
        assert_eq!(b.count_rows(), 4, "撤销恢复两行");
    }

    /// 2026-12-16 快捷键恢复：按词移动（Ctrl+←/→）与文档首尾（Ctrl+Home/End）。
    #[test]
    fn word_and_doc_edge_movement() {
        let mut a = build(&["alpha beta", "gamma"], &["alpha beta", "gamma"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm.move_h_word(&mut a, 1, false));
        assert_eq!(vm.focus().unwrap().col, 5, "词尾（alpha| beta）");
        assert!(vm.move_h_word(&mut a, 1, false));
        assert_eq!(vm.focus().unwrap().col, 6, "跳过空白到 beta 首");
        assert!(vm.move_h_word(&mut a, 1, false));
        assert_eq!(vm.focus().unwrap().col, 10, "beta 词尾");
        assert!(vm.move_h_word(&mut a, 1, false));
        assert_eq!(
            (vm.focus().unwrap().row, vm.focus().unwrap().col),
            (1, 0),
            "行尾再按 Ctrl+→ 到下一行行首"
        );
        assert!(vm.move_h_word(&mut a, -1, false));
        assert_eq!(
            (vm.focus().unwrap().row, vm.focus().unwrap().col),
            (0, 10),
            "行首 Ctrl+← 到上一行行尾"
        );
        assert!(vm.move_h_word(&mut a, -1, false));
        assert_eq!(vm.focus().unwrap().col, 6, "beta 词首");
        assert!(vm.move_h_word(&mut a, -1, false));
        assert_eq!(vm.focus().unwrap().col, 5, "空格单独成段 -> beta 前空格");
        assert!(vm.move_h_word(&mut a, -1, false));
        assert_eq!(vm.focus().unwrap().col, 0, "alpha 词首");

        // Ctrl+Home / Ctrl+End：文档首 / 文档尾（不是当前行首尾）。
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 2 }));
        assert!(vm.move_doc_edge(&mut a, true, false));
        assert_eq!(
            (vm.focus().unwrap().row, vm.focus().unwrap().col),
            (1, 5),
            "文档尾 = 末行行尾"
        );
        assert!(vm.move_doc_edge(&mut a, false, false));
        assert_eq!(
            (vm.focus().unwrap().row, vm.focus().unwrap().col),
            (0, 0),
            "文档首 = 首行行首"
        );
    }

    /// 2026-12-16 快捷键恢复：Ctrl+Enter 在当前行下方插空占位行，光标落新行首。
    #[test]
    fn insert_line_below_places_blank_row_after_current() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 1, col: 0 }));
        assert!(vm.insert_line_below(&mut a));
        assert_eq!(a.count_rows(), 3);
        assert!(a.test_null_row(1), "新行两栏缺行（画斜纹），整行不让位");
        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.side, f.col), (1, 1, 0), "光标落新行行首、保持当前栏");
        // 在新行键入 -> 该栏转正
        assert!(vm.type_text(&mut a, "X"));
        vm.flush(&mut a);
        assert_eq!(vm.cell(1, 1).unwrap().text, "X");
        assert!(a.test_null_row(1) == false, "一栏有内容后不再是双缺占位行");
    }

    /// 2026-12-16 快捷键恢复：Shift+Tab 反缩进（选区逐行、一次撤销组、光标左移）。
    #[test]
    fn outdent_strips_one_indent_level_for_selection_and_current_row() {
        let mut a = build(
            &["\tfoo", "  bar", "    baz", "nope"],
            &["\tfoo", "  bar", "    baz", "nope"],
        );
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        // 选中第 0..2 行（尾端在第 2 行行内）→ 三行一起反缩进一档。
        assert!(vm.set_selection_range(&mut a, 0, (0, 0), (2, 3)));
        assert!(vm.outdent(&mut a, 4));
        assert_eq!(vm.cell(0, 0).unwrap().text, "foo", "TAB 删一个");
        assert_eq!(vm.cell(1, 0).unwrap().text, "bar", "2 空格删到上限");
        assert_eq!(vm.cell(2, 0).unwrap().text, "baz", "4 空格删 4 个");
        assert_eq!(vm.cell(3, 0).unwrap().text, "nope", "选区外不动");
        let sel = vm.selection().unwrap();
        assert_eq!(sel.anchor, (0, 0));
        assert_eq!(sel.head, (2, 0), "端点落在被删缩进里收到行首");
        assert!(vm.undo(&mut a), "整批一个撤销组");
        assert_eq!(vm.cell(0, 0).unwrap().text, "\tfoo");
        assert_eq!(vm.cell(1, 0).unwrap().text, "  bar");
        assert_eq!(vm.cell(2, 0).unwrap().text, "    baz");

        // 无选区只作用当前行；光标在被删缩进后按字节左移。
        assert!(vm.set_caret_at(&mut a, 0, 0, 2, false));
        assert!(vm.outdent(&mut a, 4));
        assert_eq!(vm.cell(0, 0).unwrap().text, "foo");
        assert_eq!(vm.focus().unwrap().col, 1, "列 2 减掉删掉的 1 个 TAB");

        // 本来就没缩进：不产生改动、不记撤销。
        vm.set_focus(Some(Focus { row: 3, side: 0, col: 0 }));
        let depth = vm.undo_depth();
        assert!(!vm.outdent(&mut a, 4));
        assert_eq!(vm.undo_depth(), depth);
    }

    /// 2026-12-16：逻辑段（bands）与着色块（parts）分开——混合串逻辑仍一段，颜色按类型分块。
    #[test]
    fn mixed_band_keeps_one_logical_segment_with_type_colored_parts() {
        let mut a = build(
            &["a", "hello world", "extra line", "c", "d"],
            &["a", "hello there", "c", "d"],
        );
        a.mark_version();
        let mut vm = ViewManager::new();
        vm.invalidate();
        vm.refresh(&a, [None, None]);
        let nav = vm.nav().unwrap();
        assert_eq!(nav.bands.len(), 1, "逻辑段不拆：F7/段计数仍是一段");
        assert_eq!((nav.bands[0].from, nav.bands[0].to), (1, 3));
        assert_eq!(
            nav.parts.iter().map(|p| (p.from, p.to, p.class)).collect::<Vec<_>>(),
            vec![(1, 2, 0), (2, 3, 1)],
            "着色块按实际类型分开：改过一段 + 仅第 0 栏一段"
        );
        assert_eq!(nav.class_at(1), Some(0));
        assert_eq!(nav.class_at(2), Some(1));
    }

    /// E2：换表（外部重载）后新 `Aligner` 的 `rev` 可能从 1 重起——`invalidate` 后才重取。
    #[test]
    fn invalidate_refetches_after_new_aligner_with_same_rev() {
        let a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.rows().len(), 2);
        assert_eq!(a.rev(), 1);

        let b = build(&["x", "y", "z"], &["x", "y", "z"]);
        assert_eq!(b.rev(), 1, "新 Aligner 的 rev 也从 1 起");
        assert!(!vm.refresh(&b, [None, None]), "光比 rev 认不出换表（所以要有 invalidate）");
        vm.invalidate();
        assert!(vm.refresh(&b, [None, None]));
        assert_eq!(vm.rows().len(), 3, "重取后是新表的一窗");
        assert_eq!(vm.nav_fetches(), 2, "导航也重取");
    }
    // ============================================================ E3：行内编辑器

    /// E3：打字只进缓冲（**临时文本不进表**）；`flush` 才写表、抬版本、刷新窗；落盘是新字。
    #[test]
    fn typing_stays_in_buffer_until_flush() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm.begin_edit(&a));
        assert_eq!(vm.inline().map(|b| b.text.as_str()), Some("a"));

        assert!(vm.input_text(&mut a, "X"));
        assert_eq!(vm.inline().unwrap().text, "Xa", "缓冲里是新字");
        assert_eq!(vm.focus().unwrap().col, 1, "焦点列跟着缓冲走");
        // 临时文本不进表：表、窗都还是旧字；版本没动。
        assert_eq!(a.get_view(0, 8).rows[0].a.as_ref().unwrap().text, "a");
        assert_eq!(vm.cell(0, 0).unwrap().text, "a");
        let rev0 = a.rev();
        assert_eq!(a.rev(), rev0);
        assert_eq!(vm.status().unwrap().diff, 0, "还没提交，状态栏不变");

        // 保存前 flush：写表 + 版本 + 刷新窗；落盘内容是新字。
        assert!(vm.flush(&mut a));
        assert_eq!(a.rev(), rev0 + 1);
        assert_eq!(vm.cell(0, 0).unwrap().text, "Xa");
        assert_eq!(vm.status().unwrap().diff, 1, "提交后刷新必带状态栏（reflow）");
        assert!(vm.inline().is_none(), "提交后缓冲结束");
        assert_eq!(vm.focus().unwrap().col, 1, "列保持");
        assert_eq!(a.get_edited_doc(0), vec![(1, "Xa\nb".to_string())]);
        assert!(!vm.flush(&mut a), "没东西可提交 → false");
    }

    /// E3：改回原样（dirty=false）→ `flush` 不写表、不抬版本；空输入/行首退格不出事。
    #[test]
    fn flush_without_real_change_writes_nothing() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
        assert!(vm.begin_edit(&a));
        assert!(!vm.input_text(&mut a, ""), "空输入无事");
        assert!(vm.input_text(&mut a, "Z"));
        assert!(vm.backspace(), "退格删掉 Z");
        assert_eq!(vm.inline().unwrap().text, "a");
        assert!(!vm.inline().unwrap().dirty());
        let rev0 = a.rev();
        assert!(!vm.flush(&mut a), "改回原样 → 不提交");
        assert_eq!(a.rev(), rev0);
        assert!(a.get_edited_doc(0).is_empty());
        assert!(vm.inline().is_none(), "缓冲同样结束");

        // 行首退格：不是行内动作（并行属于 E4）→ false，缓冲不变。
        let mut vm2 = ViewManager::new();
        vm2.refresh(&a, [None, None]);
        vm2.set_focus(Some(Focus { row: 0, side: 1, col: 0 }));
        assert!(vm2.begin_edit(&a));
        assert!(!vm2.backspace());
        assert_eq!(vm2.inline().unwrap().text, "a");
    }

    /// E3：输入含换行 → **结构化行操作**（劈行）：原行留首段、后插新行（本栏有字、另一栏缺），
    /// 版本抬一次、窗刷新，光标/缓冲落到末行继续编辑；继续打字再 flush 也落盘。
    #[test]
    fn newline_input_splits_row_into_new_rows() {
        let mut a = build(&["abcd", "z"], &["abcd", "z"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 2 }));
        assert!(vm.begin_edit(&a));
        let rev0 = a.rev();
        assert!(vm.input_text(&mut a, "\n"));

        assert_eq!(a.rev(), rev0 + 1, "劈行是一组改动：一次版本");
        assert_eq!(a.count_rows(), 3, "一行劈成两行 + 原第二行");
        let v = a.get_view(0, 8);
        assert_eq!(v.rows[0].a.as_ref().unwrap().text, "ab", "原行留首段");
        assert_eq!(v.rows[0].b.as_ref().unwrap().text, "abcd", "原行另一栏不动");
        assert_eq!(v.rows[1].a.as_ref().unwrap().text, "cd", "新行本栏是后段");
        assert!(v.rows[1].b.is_none(), "新行另一栏缺行");
        assert_eq!(v.rows[2].a.as_ref().unwrap().text, "z");

        // 窗已刷新；焦点/缓冲在末行行首继续编辑。
        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.side, f.col), (1, 0, 0));
        let b = vm.inline().unwrap();
        assert_eq!((b.row, b.side, b.text.as_str(), b.col), (1, 0, "cd", 0));

        // 继续在新行打字再 flush → 盘上是新字。
        assert!(vm.input_text(&mut a, ">"));
        assert!(vm.flush(&mut a));
        assert_eq!(a.get_edited_doc(0), vec![(1, "ab\n>cd\nz".to_string())]);
    }

    /// E3：**粘贴多行**也走同一结构化路径：末行带在原尾段前，光标落粘贴尾部之后。
    #[test]
    fn paste_multiline_caret_lands_after_last_pasted_line() {
        let mut a = build(&["ab"], &["ab"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 1, col: 1 }));
        assert!(vm.begin_edit(&a));
        assert!(vm.input_text(&mut a, "X\nY"));

        assert_eq!(a.count_rows(), 2);
        let v = a.get_view(0, 8);
        assert_eq!(v.rows[0].b.as_ref().unwrap().text, "aX");
        assert_eq!(v.rows[1].b.as_ref().unwrap().text, "Yb");
        assert!(v.rows[1].a.is_none(), "新行第 0 栏缺行");
        assert_eq!(v.rows[0].a.as_ref().unwrap().text, "ab", "原行第 0 栏不动");

        let f = vm.focus().unwrap();
        assert_eq!((f.row, f.side, f.col), (1, 1, 1), "光标在末行粘贴尾部之后");
        assert_eq!(vm.inline().unwrap().text, "Yb");
    }

    /// E3：`setRow("")` = **空行**（有地址、仍在表里），不是缺行；`countRows` 不变。
    #[test]
    fn set_empty_string_is_blank_line_not_missing() {
        let mut a = build(&["ab"], &["ab"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 2 }));
        assert!(vm.begin_edit(&a));
        assert!(vm.backspace());
        assert!(vm.backspace());
        assert_eq!(vm.inline().unwrap().text, "");
        assert!(vm.flush(&mut a));

        assert_eq!(a.count_rows(), 1, "清空不是删行");
        assert!(!a.test_null_row(0), "空行还在，不是缺行");
        assert_eq!(cell_state(vm.cell(0, 0)), CellState::Blank);
        assert!(vm.cell(0, 0).unwrap().addr.is_some(), "空行有文件地址");
        assert_eq!(a.get_edited_doc(0), vec![(1, "".to_string())]);
    }

    /// E3：`begin_edit` 以焦点那格为准；别格有缓冲时拒绝（不许悄悄换格丢缓冲）；
    /// `cancel_edit` 丢弃缓冲不写表。
    #[test]
    fn begin_edit_respects_existing_buffer() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(!vm.begin_edit(&a), "没有焦点不开始");

        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm.begin_edit(&a));
        assert!(vm.input_text(&mut a, "X"));

        // 焦点切到另一格：旧格还在编辑 → 拒绝；缓冲与表都没动。
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        assert!(!vm.begin_edit(&a), "别格有缓冲：先 flush/cancel");
        assert_eq!(vm.inline().unwrap().row, 0, "缓冲还在原格");
        assert_eq!(vm.focus().unwrap().row, 1);

        // cancel：丢弃缓冲（不写表），之后可在新焦点开始编辑。
        assert!(vm.cancel_edit());
        assert!(!vm.cancel_edit(), "没缓冲可取");
        assert!(a.get_edited_doc(0).is_empty());
        assert!(vm.begin_edit(&a), "取消后可在焦点那格开始");
        assert_eq!(vm.inline().unwrap().text, "b");
        assert_eq!(vm.focus().unwrap().row, 1);

        // 换表/重载作废：未提交缓冲一起丢（不写表）。
        assert!(vm.input_text(&mut a, "Z"));
        vm.invalidate();
        assert!(vm.inline().is_none());
    }
    // ============================================================ E4：行间编辑 + 撤销栈（组）

    /// E4：连打 4 字只算一组 —— 打字期间不抬版本、`flush` 一组建一次版本；
    /// 一次撤销回退**整条**编辑（不是半个字）；重做能再回来。
    #[test]
    fn undo_redo_reverts_whole_group_once_per_group() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
        assert!(vm.begin_edit(&a));
        let rev0 = a.rev();
        for ch in ["c", "d", "e", "f"] {
            assert!(vm.input_text(&mut a, ch));
            assert_eq!(a.rev(), rev0, "打字期间不 mark");
        }
        assert_eq!(vm.inline().unwrap().text, "acdef");
        assert!(vm.flush(&mut a));
        assert_eq!(a.rev(), rev0 + 1, "整组只 mark 一次");
        assert_eq!(vm.undo_depth(), 1, "一组一格");
        assert_eq!(vm.cell(0, 0).unwrap().text, "acdef");
        assert_eq!(vm.focus().unwrap().col, 5, "光标在末尾");

        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "a", "一次撤销回退整条编辑（不是半个字）");
        assert_eq!(a.rev(), rev0 + 2, "撤销回放完 mark 一次");
        assert!(!vm.can_undo());
        assert!(vm.can_redo());

        assert!(vm.redo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "acdef");
        assert_eq!(a.rev(), rev0 + 3);
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "a");
    }

    /// E4：`insert_row` 的撤销 = `delete_row`；重做再插回来；插行一组一次版本。
    #[test]
    fn insert_row_undo_is_delete() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let rev0 = a.rev();
        let nr = vm.insert_row_at(&mut a, 0, InsertWhere::After).unwrap();
        assert_eq!(nr, 1);
        assert_eq!(a.count_rows(), 3);
        assert!(a.test_null_row(1), "新行两栏缺行");
        assert_eq!(a.rev(), rev0 + 1, "插行一组：一次版本");
        assert_eq!(vm.undo_depth(), 1);
        assert_eq!(vm.focus().map(|f| (f.row, f.side, f.col)), Some((1, 0, 0)));

        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 2, "insertRow 的撤销 = deleteRow");
        assert!(!vm.can_undo());
        assert!(vm.can_redo());

        assert!(vm.redo(&mut a));
        assert_eq!(a.count_rows(), 3);
        assert!(a.test_null_row(1), "重做再插一行空占位");
    }

    /// E4：`null_row` 的撤销 = `restore_row` 旧值；`delete_row` 只在双缺时才做；
    /// 删行的撤销 = 原位 `insert_row` + 两侧 `restore_row`。
    #[test]
    fn null_row_and_delete_undo_restore_old_values() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));

        // 置缺一格：只置缺、不删行
        assert!(vm.null_row_at(&mut a, 1, 0));
        assert_eq!(a.count_rows(), 3, "nullRow 不删行");
        let v = a.get_view(0, 8);
        assert!(v.rows[1].a.is_none(), "本栏缺行");
        assert_eq!(v.rows[1].b.as_ref().unwrap().text, "b");
        assert_eq!(vm.undo_depth(), 1);

        // 撤销 = restoreRow 旧值
        assert!(vm.undo(&mut a));
        let v = a.get_view(0, 8);
        assert_eq!(v.rows[1].a.as_ref().unwrap().text, "b", "nullRow 的撤销 = restoreRow 旧值");
        assert_eq!(v.rows[1].b.as_ref().unwrap().text, "b");

        // 有内容的行不能直接删
        assert!(!vm.delete_row_at(&mut a, 0), "不是两栏都缺 → 拒绝");
        assert_eq!(a.count_rows(), 3);
        assert_eq!(vm.undo_depth(), 0);

        // 两栏分别置缺（各一组；第二下之后两栏都缺但**不自动删**）
        assert!(vm.null_row_at(&mut a, 1, 0));
        assert!(vm.null_row_at(&mut a, 1, 1));
        assert_eq!(a.count_rows(), 3, "只置缺、不自动删");
        assert!(a.test_null_row(1), "两栏都缺");
        assert_eq!(vm.undo_depth(), 2);

        // 显式删行
        assert!(vm.delete_row_at(&mut a, 1));
        assert_eq!(a.count_rows(), 2);
        assert_eq!(vm.undo_depth(), 3);

        // 撤销删行 = 原位插回空行（两栏都缺）
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 3, "deleteRow 的撤销 = 原位 insertRow");
        assert!(a.test_null_row(1));

        // 再撤销：两栏置缺各自 restoreRow 旧值
        assert!(vm.undo(&mut a));
        assert_eq!(a.get_view(0, 8).rows[1].b.as_ref().unwrap().text, "b");
        assert!(a.get_view(0, 8).rows[1].a.is_none(), "第 0 栏还缺着");
        assert!(vm.undo(&mut a));
        let v = a.get_view(0, 8);
        assert_eq!(v.rows[1].a.as_ref().unwrap().text, "b");
        assert_eq!(v.rows[1].b.as_ref().unwrap().text, "b");
        assert!(!vm.can_undo());
    }

    /// E4：`clear_side`（设为缺行）= `NullRow` + 双缺时**同组**追加 `DeleteRow`；
    /// 删掉的是用户插入的行（无文件地址）→ 撤销恢复成 `(None, Some(旧文本))`，**不伪造地址**。
    #[test]
    fn clear_side_deletes_and_undo_keeps_no_addr() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let nr = vm.insert_row_at(&mut a, 0, InsertWhere::After).unwrap();
        assert_eq!(nr, 1);
        assert!(vm.set_row_text(&mut a, nr, 0, "X"));
        assert_eq!(vm.cell(1, 0).unwrap().text, "X");
        assert!(vm.cell(1, 0).unwrap().addr.is_none(), "插入行没有文件地址");
        let depth = vm.undo_depth();
        let rev = a.rev();

        // 设为缺行：第 0 栏置缺 → 两栏都缺 → 同一组里显式删行
        assert!(vm.clear_side(&mut a, nr, 0));
        assert_eq!(a.count_rows(), 2, "行被删掉了");
        assert_eq!(vm.undo_depth(), depth + 1, "置缺+删行 是同一格撤销");
        assert_eq!(a.rev(), rev + 1, "同组只 mark 一次");

        // 撤销：原位插回 + 两侧 restore；无地址格只能是 (None, Some("X"))
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 3);
        let v = a.get_view(0, 8);
        let c = v.rows[1].a.as_ref().expect("第 0 栏的 X 回来了");
        assert_eq!(c.text, "X");
        assert!(c.addr.is_none(), "不伪造地址");
        assert!(v.rows[1].b.is_none());
        assert_eq!(cell_state(vm.cell(1, 0)), CellState::Inserted);
    }

    /// E4：`clear_content`（设为空行）= 每行 `SetRow ""`（同组）；空行有地址、不删行、不是缺行。
    #[test]
    fn clear_content_makes_blank_lines_in_one_group() {
        let mut a = build(&["a", "b", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let rev = a.rev();
        assert!(vm.clear_content(&mut a, 0..2, 0));
        assert_eq!(a.rev(), rev + 1, "多行清空同组只 mark 一次");
        assert_eq!(vm.undo_depth(), 1, "整段是一个撤销格");
        assert_eq!(a.count_rows(), 3, "设为空行不是删行");
        for r in 0..2 {
            assert!(!a.test_null_row(r), "空行不是缺行");
            assert_eq!(cell_state(vm.cell(r, 0)), CellState::Blank);
            assert!(vm.cell(r, 0).unwrap().addr.is_some(), "空行有地址");
        }
        assert_eq!(vm.cell(2, 0).unwrap().text, "c", "范围外不动");
        assert!(!vm.clear_content(&mut a, 0..2, 0), "已经是空行 → 不写表");

        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "a");
        assert_eq!(vm.cell(1, 0).unwrap().text, "b");
        assert!(!vm.can_undo());
    }

    /// E4：编辑后重配把行并掉（4→3）→ 关组刷新后**光标回到被编辑的格**（行列）。
    #[test]
    fn realign_caret_returns_to_edited_cell_after_merge() {
        let mut a = build(&["a", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(a.count_rows(), 3);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));

        let nr = vm.insert_row_at(&mut a, 0, InsertWhere::After).unwrap();
        assert_eq!(nr, 1);
        assert_eq!(a.count_rows(), 4);
        assert_eq!(vm.focus().map(|f| (f.row, f.side, f.col)), Some((1, 0, 0)));

        // 在新行第 0 栏写 "b"（"对面的行"）：关组重配后 4 行并回 3 行
        assert!(vm.begin_edit(&a));
        assert!(vm.input_text(&mut a, "b"));
        assert!(vm.flush(&mut a));
        assert_eq!(a.count_rows(), 3, "重配把 4 行并回 3 行");
        for r in 0..3 {
            assert_eq!(vm.kind(r), Some(Kind::Same), "三行全相同（b 配上 b）");
        }
        let f = vm.focus().expect("光标不能丢");
        assert_eq!((f.row, f.side, f.col), (1, 0, 1), "光标回到被编辑的行和列");
        assert_eq!(vm.cell(1, 0).unwrap().text, "b");
        assert!(vm.inline().is_none());
    }

    /// E4：**同一格撤销里可混行内 + 行间**：没 flush 的缓冲 + 置缺 并入同一组，一次撤销全退。
    #[test]
    fn mixed_inline_and_row_action_share_one_group() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 1, side: 0, col: 1 }));
        assert!(vm.begin_edit(&a));
        assert!(vm.input_text(&mut a, "Z")); // 缓冲 "bZ"（还没进表）
        let rev0 = a.rev();

        assert!(vm.null_row_at(&mut a, 1, 0)); // 行间动作：先把缓冲并进本组
        assert_eq!(a.rev(), rev0 + 1, "行内 + 行间混在一组：只 mark 一次");
        assert_eq!(vm.undo_depth(), 1, "一组一格");
        assert!(vm.cell(1, 0).is_none());

        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(1, 0).unwrap().text, "b", "一次撤销回到编辑之前（字和置缺一起退）");
        assert_eq!(vm.kind(1), Some(Kind::Same));
        assert!(!vm.can_undo());
    }

    /// E4：换页 / detach / 重开 → 栈清空；空栈撤销/重做返回 `false`；`invalidate` 也清历史。
    #[test]
    fn history_cleared_on_page_change() {
        let mut a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(!vm.can_undo());
        assert!(!vm.undo(&mut a), "空栈撤销 → false");
        assert!(!vm.redo(&mut a));

        let _ = vm.insert_row_at(&mut a, 0, InsertWhere::After);
        assert!(vm.can_undo());
        assert!(vm.undo(&mut a));
        assert!(vm.can_redo());
        assert!(!vm.can_undo());

        // 换页：栈清空
        vm.clear_history();
        assert!(!vm.can_undo());
        assert!(!vm.can_redo());
        assert_eq!(vm.undo_depth(), 0);
        assert!(!vm.redo(&mut a), "清空后不能重做");
        assert_eq!(a.count_rows(), 2);

        // 重载换表：历史同样清
        let _ = vm.insert_row_at(&mut a, 0, InsertWhere::After);
        assert!(vm.can_undo());
        vm.invalidate();
        assert!(!vm.can_undo(), "invalidate 清历史");
        assert!(!vm.can_redo());
    }
    /// 导航条按**对齐表行下标**定位（不是文件 x% / 块号）：点击比例先换算成行下标，
    /// 当前段按行落在哪个段记；`F7` 同样记下停在哪一段（导航条加框用）。
    #[test]
    fn nav_click_and_f7_use_aligned_row_index_and_track_band() {
        let a = build(&["a", "b", "c", "d"], &["a", "B", "c", "D"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_viewport_rows(2);
        assert_eq!(vm.click_nav(&a, 0.5), Some(2), "0.5 × 4 行 = 对齐行 2");
        assert_eq!(vm.focus().unwrap().row, 2);
        assert_eq!(vm.current_band(), None, "行 2 不在差异段里");
        assert_eq!(vm.click_nav(&a, 0.3), Some(1), "0.3 × 4 = 1.2 → 行 1");
        assert_eq!(vm.focus().unwrap().row, 1);
        assert_eq!(vm.current_band(), Some(0), "行 1 落在第一段");
        assert!(vm.in_camera(1), "镜头滚到能看见命中行");
        assert_eq!(vm.view_top(), 0, "行 1 在镜头内，到顶就停 0");
        vm.goto_row(&a, 0);
        let (target, _) = vm.f7(&a, true).unwrap();
        assert_eq!(target, 1, "F7 跳到下一段段首（对齐行下标）");
        assert_eq!(vm.current_band(), Some(0));
    }

    // ============================================================ E6b：光标移动 / 点选 / 键入（总控算光标）

    /// 光标移动、Shift 扩选、行首尾、全选、`type_text`（未落笔进缓冲；换格先 flush 关组）、
    /// `delete_forward`、镜头随行移动（不换窗）。都在 `ViewManager`，渲染层只转交按键。
    #[test]
    fn cursor_move_select_type_and_camera_follow() {
        let mut a = build(&["abc", "d", "ef"], &["abc", "d", "ef"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));

        // 左右：列按字符边界走；行尾再右 → 下一行行首；行首再左 → 上一行行尾
        assert!(vm.move_h(&mut a, 1, false));
        assert_eq!(vm.focus().unwrap().col, 2);
        assert!(vm.move_h(&mut a, -1, false));
        assert_eq!(vm.focus().unwrap().col, 1);
        assert!(vm.set_caret_at(&mut a, 0, 0, 3, false));
        assert!(vm.move_h(&mut a, 1, false));
        assert_eq!((vm.focus().unwrap().row, vm.focus().unwrap().col), (1, 0));
        assert!(vm.move_h(&mut a, -1, false));
        assert_eq!((vm.focus().unwrap().row, vm.focus().unwrap().col), (0, 3));

        // 上下：列钳到目标格文本长
        assert!(vm.move_v(&mut a, 1, false));
        assert_eq!((vm.focus().unwrap().row, vm.focus().unwrap().col), (1, 1));
        assert!(vm.move_v(&mut a, 1, false));
        assert_eq!((vm.focus().unwrap().row, vm.focus().unwrap().col), (2, 1));
        assert!(vm.move_line_edge(&mut a, true, false));
        assert_eq!(vm.focus().unwrap().col, 2);
        assert!(vm.move_line_edge(&mut a, false, false));
        assert_eq!(vm.focus().unwrap().col, 0);

        // Shift 扩选：锚点留在起点，头跟光标；不扩选清选区
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm.move_h(&mut a, 1, true));
        assert!(vm.move_h(&mut a, 1, true));
        let sel = vm.selection().unwrap();
        assert_eq!((sel.side, sel.anchor, sel.head), (0, (0, 0), (0, 2)));
        assert_eq!(vm.selected_or_line_text(), "ab");
        assert!(vm.move_h(&mut a, 1, true));
        assert_eq!(vm.selection().unwrap().head, (0, 3));
        assert!(vm.move_h(&mut a, 1, true)); // 跨到下一行行首
        assert_eq!(vm.selection().unwrap().head, (1, 0));
        assert_eq!(vm.selected_or_line_text(), "abc\n");
        assert!(vm.move_h(&mut a, 1, false));
        assert!(vm.selection().is_none(), "不扩选 → 清选区");

        // 键入：未落笔进缓冲（不进表）；换格移动先 flush 关组，撤销整组回退
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
        assert!(vm.type_text(&mut a, "X"));
        assert_eq!(vm.cell(0, 0).unwrap().text, "abc", "缓冲未落表");
        assert_eq!(vm.inline().unwrap().text, "aXbc");
        assert_eq!(vm.focus().unwrap().col, 2);
        assert!(vm.type_text(&mut a, "Y"));
        assert_eq!(vm.inline().unwrap().text, "aXYbc");
        assert!(vm.move_v(&mut a, 1, false), "移动先 flush");
        assert_eq!(vm.cell(0, 0).unwrap().text, "aXYbc", "已落表");
        assert!(vm.inline().is_none());
        assert!(vm.can_undo());
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "abc", "整组一次撤销");
        assert!(!vm.can_undo());

        // Delete 键：删光标后一个字；行尾 → 并入本侧下一行（并行）
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 1 }));
        assert!(vm.delete_forward(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "ac");
        vm.set_caret_at(&mut a, 0, 0, 2, false);
        assert!(vm.delete_forward(&mut a), "行尾 Delete 把本侧下一行接上来");
        assert_eq!(vm.cell(0, 0).unwrap().text, "acd");
        assert!(vm.cell(1, 0).is_none(), "下一行本侧置缺（对侧 d 还在）");
        assert_eq!(vm.cell(1, 1).unwrap().text, "d");
        assert_eq!(vm.focus().map(|f| (f.row, f.col)), Some((0, 2)), "光标留在原行尾");
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "ac");
        assert_eq!(vm.cell(1, 0).unwrap().text, "d");

        // 全选：选区覆盖整栏；选区文本整栏拼接
        let mut b = build(&["ab", "cd"], &["ab", "cd"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        vm2.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm2.select_all(&mut b));
        let sel = vm2.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((0, 0), (1, 2)));
        assert_eq!(vm2.focus().map(|f| (f.row, f.col)), Some((1, 2)));
        assert_eq!(vm2.selected_or_line_text(), "ab\ncd");
    }

    /// 2026-12-17：多行选区删除 / 剪切——整行内容都在选区里的行应当**置缺行**
    /// （不是「设为空行」）：单侧有内容的行留对侧（变仅对侧）；对侧也缺则同组删对齐行。
    #[test]
    fn delete_multiline_selection_turns_full_rows_into_missing_rows() {
        // 仅第 1 栏多三行（b1/c2/d3）：全选右侧这三行 → 三行双缺 → 同组删掉，只剩第 0 行。
        let mut a = build(&["a"], &["a", "b1", "c2", "d3"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(a.count_rows(), 4);
        assert_eq!(vm.kind(1), Some(Kind::Only1));
        assert!(vm.set_selection_range(&mut a, 1, (1, 0), (3, 2)));
        assert!(vm.delete_forward(&mut a), "Delete 删整段");
        assert_eq!(a.count_rows(), 1, "对侧也缺的三行整行删掉");
        assert_eq!(vm.cell(0, 1).unwrap().text, "a");
        assert!(vm.selection().is_none());
        // 撤销整组恢复四行（缺行回来，不是空行）
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 4);
        assert_eq!(vm.kind(1), Some(Kind::Only1));
        assert_eq!(vm.cell(2, 1).unwrap().text, "c2");

        // 两栏都有内容的行：整行选中删除 → 该侧缺行、对侧还在（Only 对侧），行不消失。
        let mut b = build(&["abcde", "xy", "tail"], &["abcde", "xy", "tail"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        assert!(vm2.set_selection_range(&mut b, 0, (0, 0), (1, 2)));
        assert!(vm2.delete_forward(&mut b));
        assert_eq!(b.count_rows(), 3, "一行只缺一侧，对齐行还在");
        assert!(vm2.cell(0, 0).is_none(), "首行从行首起整行选中 → 置缺行");
        assert!(vm2.cell(1, 0).is_none(), "尾行选中到行尾（全行）→ 置缺行");
        assert_eq!(vm2.cell(0, 1).unwrap().text, "abcde");
        assert_eq!(vm2.kind(2), Some(Kind::Same), "选区外不动");

        // 单行全选整行内容删除 = 同口径置缺行；而「设为空行」仍保留行（两件事）。
        let mut c = build(&["abc", "next"], &["abc", "next"]);
        let mut vm3 = ViewManager::new();
        vm3.refresh(&c, [None, None]);
        assert!(vm3.set_selection_range(&mut c, 0, (0, 0), (0, 3)));
        assert!(vm3.delete_forward(&mut c));
        assert!(vm3.cell(0, 0).is_none(), "整行删除是缺行");
        assert_eq!(vm3.cell(0, 1).unwrap().text, "abc");
        assert!(vm3.undo(&mut c));
        assert_eq!(vm3.cell(0, 0).unwrap().text, "abc");
        // 清空行（ClearContent）仍留空行
        assert!(vm3.set_selection_range(&mut c, 0, (0, 0), (0, 3)));
        assert!(vm3.ctx_clear_rows(&mut c, 0, 0));
        assert_eq!(vm3.cell(0, 0).unwrap().text, "", "设为空行：行还在、内容为空");
        assert!(vm3.cell(0, 0).unwrap().addr.is_some());
    }

    /// 2026-12-17：编辑日志事实——每个提交组记一条 `TextEditNote`（动作类别 + 侧），
    /// 撤销/重做各记一条；没实改/还在行内缓冲不记。
    #[test]
    fn edit_notes_follow_committed_actions() {
        let mut a = build(&["abc", "def"], &["abc", "Xef"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let _ = vm.take_edit_notes();

        // 写同文不记；整行改写（没贴标签）按行内文本编辑记。
        assert!(!vm.set_row_text(&mut a, 0, 0, "abc"));
        assert!(vm.take_edit_notes().is_empty());
        assert!(vm.set_row_text(&mut a, 0, 0, "ab"));
        assert_eq!(
            vm.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Text, side: 0, line: "0%-1".into() }]
        );

        // 右侧选区删除 → DeleteSelection(右侧)；撤销 / 重做各记一条。
        assert!(vm.set_selection_range(&mut a, 1, (1, 1), (1, 3)));
        assert!(vm.delete_forward(&mut a));
        assert_eq!(
            vm.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::DeleteSelection, side: 1, line: "0%-2".into() }]
        );
        assert!(vm.undo(&mut a));
        assert_eq!(
            vm.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Undo, side: 1, line: "0%-2".into() }]
        );
        assert!(vm.redo(&mut a));
        assert_eq!(
            vm.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Redo, side: 1, line: "0%-2".into() }]
        );

        // 单字符输入：行内缓冲没提交不记；flush 落表成组后记 Text。
        let mut b = build(&["abc"], &["abc"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        assert!(vm2.set_caret_at(&mut b, 0, 0, 1, false));
        assert!(vm2.type_text(&mut b, "Z"));
        assert!(vm2.take_edit_notes().is_empty(), "还没落表");
        vm2.flush(&mut b);
        assert_eq!(
            vm2.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Text, side: 0, line: "0%-1".into() }]
        );

        // 回车拆行 → SplitRow；Ctrl+Enter 插行 → InsertRow；设为空行 → ClearRows；设缺行 → ClearSide。
        assert!(vm2.type_text(&mut b, "\n"));
        vm2.flush(&mut b);
        assert_eq!(
            vm2.take_edit_notes().iter().map(|n| n.kind).collect::<Vec<_>>(),
            vec![TextEditKind::SplitRow]
        );
        assert!(vm2.insert_line_below(&mut b));
        let notes = vm2.take_edit_notes();
        assert_eq!(
            notes.iter().map(|n| n.kind).collect::<Vec<_>>(),
            vec![TextEditKind::InsertRow]
        );
        assert_eq!(notes[0].line, "0%-1", "插行对象地址取锚点行");
        assert!(vm2.clear_content(&mut b, 0..1, 0));
        let notes = vm2.take_edit_notes();
        assert_eq!(
            notes.iter().map(|n| n.kind).collect::<Vec<_>>(),
            vec![TextEditKind::ClearRows]
        );
        assert_eq!(notes[0].line, "0%-1");
        assert!(vm2.null_row_at(&mut b, 0, 0));
        let notes = vm2.take_edit_notes();
        assert_eq!(
            notes.iter().map(|n| n.kind).collect::<Vec<_>>(),
            vec![TextEditKind::ClearSide]
        );
        assert_eq!(notes[0].line, "0%-1");

        // 粘贴替换选区（单行）是一组 → 只记 Paste；剪切/无选区删除/清空行分得开。
        let mut c = build(&["abcd", "efgh"], &["abcd", "efgh"]);
        let mut vm3 = ViewManager::new();
        vm3.refresh(&c, [None, None]);
        assert!(vm3.set_selection_range(&mut c, 0, (0, 1), (0, 3)));
        assert!(vm3.ctx_paste(&mut c, "ZZ"));
        assert_eq!(
            vm3.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Paste, side: 0, line: "0%-1".into() }]
        );
        assert!(vm3.set_selection_range(&mut c, 0, (0, 0), (0, 2)));
        assert!(vm3.ctx_cut_selection_or_row(&mut c, 0, 0));
        assert_eq!(
            vm3.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::Cut, side: 0, line: "0%-1".into() }]
        );
        vm3.set_selection(None);
        assert!(vm3.ctx_delete_selection_or_row(&mut c, 1, 0));
        assert_eq!(
            vm3.take_edit_notes(),
            vec![TextEditNote { kind: TextEditKind::ClearRow, side: 0, line: "0%-2".into() }]
        );
    }

    /// 2026-12-16：Delete / Backspace 在有选区时必须先删选区（与右键「删除」同路），
    /// 不能仍删光标后/前一个字；无选区时保持原行为。单测覆盖同行/跨行选区与撤销。
    #[test]
    fn delete_and_backspace_remove_selection_first() {
        // Delete 键 + 同行选区：删选中 "bc"，光标落选区首，选区清空。
        let mut a = build(&["abcd", "efgh"], &["abcd", "efgh"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(vm.set_selection_range(&mut a, 0, (0, 1), (0, 3)));
        assert!(vm.delete_forward(&mut a), "有选区时 Delete 应删选区");
        assert_eq!(vm.cell(0, 0).unwrap().text, "ad");
        assert!(vm.selection().is_none(), "删完清选区");
        assert_eq!(vm.focus().map(|f| (f.row, f.col)), Some((0, 1)));
        assert!(vm.undo(&mut a), "删选区是一步可撤销");
        assert_eq!(vm.cell(0, 0).unwrap().text, "abcd");

        // Delete 键 + 跨行选区：首行前缀 + 尾行后缀**合并成一行**，其余被覆盖行本侧置缺。
        assert!(vm.set_selection_range(&mut a, 0, (0, 2), (1, 2)));
        assert!(vm.delete_forward(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "abgh", "首行前缀 ab + 尾行后缀 gh 合并");
        assert!(vm.cell(1, 0).is_none(), "尾行本侧置缺（对侧 efgh 还在）");
        assert!(vm.selection().is_none());
        assert_eq!(vm.focus().map(|f| (f.row, f.col)), Some((0, 2)));

        // Delete 键无选区：仍删光标后一个字。
        let mut b = build(&["abcd"], &["abcd"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        assert!(vm2.set_caret_at(&mut b, 0, 0, 1, false));
        assert!(vm2.delete_forward(&mut b));
        assert_eq!(vm2.cell(0, 0).unwrap().text, "acd");

        // Backspace + 选区：同样先删选区（否则会误删光标前一字）。
        let mut c = build(&["abcd"], &["abcd"]);
        let mut vm3 = ViewManager::new();
        vm3.refresh(&c, [None, None]);
        assert!(vm3.set_selection_range(&mut c, 0, (0, 1), (0, 3)));
        assert!(vm3.backspace_key(&mut c));
        assert_eq!(vm3.cell(0, 0).unwrap().text, "ad");
        assert!(vm3.selection().is_none());
        assert_eq!(vm3.focus().map(|f| (f.row, f.col)), Some((0, 1)));

        // 无选区 Backspace：仍删光标前一个字。
        let mut d = build(&["abcd"], &["abcd"]);
        let mut vm4 = ViewManager::new();
        vm4.refresh(&d, [None, None]);
        assert!(vm4.set_caret_at(&mut d, 0, 0, 2, false));
        assert!(vm4.backspace_key(&mut d));
        assert_eq!(vm4.inline().unwrap().text, "acd", "退格先进行内缓冲");
        vm4.flush(&mut d);
        assert_eq!(vm4.cell(0, 0).unwrap().text, "acd");
    }

    /// 2026-12-27：行首 Backspace 并入本侧上一行行尾；行尾 Delete 并入本侧下一行行首；
    /// 中间隔着缺行格（本侧没有那行）时跳过，只并本侧自己的上下行；整步可撤销。
    #[test]
    fn backspace_at_line_start_and_delete_at_line_end_join_lines() {
        // 行首退格：把第 1 行接到第 0 行行尾，光标落在接缝处；整步撤销。
        let mut a = build(&["ab", "cd", "ef"], &["ab", "cd", "ef"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(vm.set_caret_at(&mut a, 1, 0, 0, false));
        assert!(vm.backspace_key(&mut a));
        assert_eq!(vm.cell(0, 0).map(|c| c.text.as_str()), Some("abcd"));
        assert!(vm.cell(1, 0).is_none(), "被并进来的第 1 行本侧置缺");
        assert_eq!(
            vm.focus().map(|f| (f.row, f.col)),
            Some((0, 2)),
            "光标落在接缝（原上一行行尾）"
        );
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(1, 0).unwrap().text, "cd");

        // 行内缓冲有改动时行首退格：先退掉行内字，回到行首再并行（缓冲文本随行并入上一行）。
        assert!(vm.set_caret_at(&mut a, 1, 0, 0, false));
        assert!(vm.type_text(&mut a, "X"));
        assert!(vm.backspace_key(&mut a), "X 后光标在 1，先退掉 X");
        assert!(vm.backspace_key(&mut a), "光标回到行首 → 并行");
        assert_eq!(vm.cell(0, 0).map(|c| c.text.as_str()), Some("abcd"));
        assert!(vm.undo(&mut a), "并行一步可撤销");
        assert_eq!(vm.cell(1, 0).unwrap().text, "cd");

        // 行尾 Delete：把第 1 行接到第 0 行行尾，光标留在原行尾。
        assert!(vm.set_caret_at(&mut a, 0, 0, 2, false));
        assert!(vm.delete_forward(&mut a));
        assert_eq!(vm.cell(0, 0).map(|c| c.text.as_str()), Some("abcd"));
        assert_eq!(vm.focus().map(|f| (f.row, f.col)), Some((0, 2)));
        assert!(vm.undo(&mut a));
        assert_eq!(vm.cell(1, 0).unwrap().text, "cd");

        // 本侧缺行格隔着（仅对侧独有的行）：跳过它，只并本侧自己的下一行。
        let mut b = build(&["ab", "ef"], &["ab", "only-b", "ef"]);
        let mut vm2 = ViewManager::new();
        vm2.refresh(&b, [None, None]);
        assert_eq!(b.count_rows(), 3);
        assert!(vm2.set_caret_at(&mut b, 0, 0, 2, false));
        assert!(vm2.delete_forward(&mut b));
        let side0: Vec<String> = (0..b.count_rows())
            .filter_map(|r| vm2.cell(r, 0).map(|c| c.text.clone()))
            .collect();
        assert_eq!(side0, vec!["abef".to_string()], "跳过缺行格，接到本侧下一行");
        assert!(vm2.undo(&mut b));
        assert_eq!(vm2.cell(0, 0).unwrap().text, "ab");
        assert!(vm2.cell(2, 0).is_some(), "撤销后下一行回来");
    }

    /// E1b：输入法组字/上屏状态机（先替换旧组字区，再上屏替换；unmark 只清标记）。
    #[test]
    fn ime_composition_replaces_marked_and_commits() {
        let mut a = build(&["abcd", "ef"], &["abcd", "ef"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(vm.set_caret_at(&mut a, 0, 0, 1, false));

        // 组字：连续更新必须替换上一段，不能叠加
        assert!(vm.ime_replace_range(&mut a, None, "n", true));
        assert_eq!(vm.inline().unwrap().text, "anbcd");
        assert_eq!(vm.ime_marked(), Some((0, 0, 1, 2)));
        assert!(vm.ime_replace_range(&mut a, None, "ni", true));
        assert_eq!(vm.inline().unwrap().text, "anibcd", "替换旧组字区，不是叠加");
        assert_eq!(vm.ime_marked(), Some((0, 0, 1, 3)));
        assert_eq!(vm.focus().unwrap().col, 3);
        // 组字取消（空串）：拼音不留、标记清掉
        assert!(vm.ime_replace_range(&mut a, None, "", true));
        assert_eq!(vm.inline().unwrap().text, "abcd");
        assert!(vm.ime_marked().is_none());

        // 再组字并上屏：替换组字区、清标记、光标落新文本后
        assert!(vm.ime_replace_range(&mut a, None, "ni", true));
        assert!(vm.ime_replace_range(&mut a, None, "你", false));
        assert_eq!(vm.inline().unwrap().text, "a你bcd");
        assert!(vm.ime_marked().is_none());
        assert_eq!(vm.focus().unwrap().col, 1 + "你".len());
        assert!(vm.flush(&mut a), "落表");
        assert_eq!(vm.cell(0, 0).unwrap().text, "a你bcd");

        // unmark 只清标记、正文留着；平台给区间时按区间替换
        assert!(vm.set_caret_at(&mut a, 0, 0, 0, false));
        assert!(vm.ime_replace_range(&mut a, None, "hao", true));
        assert_eq!(vm.ime_marked(), Some((0, 0, 0, 3)));
        vm.ime_unmark();
        assert!(vm.ime_marked().is_none());
        assert_eq!(vm.inline().unwrap().text, "haoa你bcd", "unmark 不吃字");
        assert!(vm.ime_replace_range(&mut a, Some((0, 3)), "好", false));
        assert_eq!(vm.inline().unwrap().text, "好a你bcd");
        assert!(vm.flush(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "好a你bcd");

        // 有选区时：组字/上屏替换的是选区（同格）
        assert!(vm.set_selection_range(&mut a, 0, (0, 0), (0, "好".len())));
        assert!(vm.ime_replace_range(&mut a, None, "X", false));
        assert_eq!(vm.inline().unwrap().text, "Xa你bcd");
        assert!(vm.selection().is_none(), "替换后选区清掉");
        assert!(vm.flush(&mut a));
        assert_eq!(vm.cell(0, 0).unwrap().text, "Xa你bcd");
    }

    /// E1b：拖选语义——按下定 anchor，鼠标移动按 extend 扩选（跨行选区）。
    #[test]
    fn drag_select_extends_from_press_anchor_across_rows() {
        let mut a = build(&["abcd", "efgh", "ij"], &["abcd", "efgh", "ij"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        // 按下落在 (0,1)，无选区
        assert!(vm.set_caret_at(&mut a, 0, 0, 1, false));
        assert!(vm.selection().is_none());
        // 拖到同一行 (0,3)
        assert!(vm.set_caret_at(&mut a, 0, 0, 3, true));
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((0, 1), (0, 3)));
        assert_eq!(vm.selected_or_line_text(), "bc");
        // 继续拖跨行到 (2,1)：anchor 保持按下点，head 跟手
        assert!(vm.set_caret_at(&mut a, 2, 0, 1, true));
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((0, 1), (2, 1)));
        assert_eq!(vm.selected_or_line_text(), "bcd\nefgh\ni");
        // 反向拖回起点左侧 → 支持反选（anchor > head）
        assert!(vm.set_caret_at(&mut a, 0, 0, 0, true));
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((0, 1), (0, 0)));
        assert_eq!(vm.selected_or_line_text(), "a");
        // 不按左键的普通点击：清选区重新落点
        assert!(vm.set_caret_at(&mut a, 1, 0, 2, false));
        assert!(vm.selection().is_none());
    }

    /// 镜头（非整窗）下的光标移动：目标行在窗口内但不在镜头里 → 只滚镜头，不换窗。
    #[test]
    fn cursor_move_keeps_window_and_scrolls_camera() {
        let rows: Vec<String> = (0..20).map(|i| format!("l{i}")).collect();
        let refs: Vec<&str> = rows.iter().map(|s| s.as_str()).collect();
        let mut a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_want(&a, 20);
        vm.set_viewport_rows(4);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        for _ in 0..6 {
            assert!(vm.move_v(&mut a, 1, false));
        }
        assert_eq!(vm.base(), 0, "仍在窗口里：不换窗");
        assert_eq!(vm.view_top(), 3, "镜头滚到 6 - 3 = 3");
        assert!(vm.in_camera(6));
    }

    /// 过滤器真的过滤显示行：差异/相同/上下文三档的可见集合、隐藏行的行号映射、
    /// 光标落到最近可见行、上下移动跳过隐藏行、编辑让差异行消失后光标自动收回到可见行。
    #[test]
    fn filters_project_rows_and_skip_hidden() {
        let left: Vec<String> = (0..40).map(|i| format!("l{i}")).collect();
        let mut right = left.clone();
        right[10] = "X10".to_string();
        right[30] = "X30".to_string();
        let lrefs: Vec<&str> = left.iter().map(|s| s.as_str()).collect();
        let rrefs: Vec<&str> = right.iter().map(|s| s.as_str()).collect();
        let mut a = build(&lrefs, &rrefs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.display_total(), 40, "全部档显示 40 行");

        // 差异档：只留改过的两行（对齐行 10 / 30）；窗口里第 i 行按自己的对齐身份认。
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert!(vm.set_filter(&a, TextFilter::Diff));
        assert_eq!(vm.display_total(), 2);
        assert_eq!(vm.rows().len(), 2);
        assert_eq!((vm.row_id_at(0), vm.row_id_at(1)), (Some(10), Some(30)));
        assert_eq!(vm.cell(10, 0).expect("隐藏行按对齐下标也能取到").text, "l10");
        assert!(vm.cell(0, 0).is_none(), "被隐藏的行不在窗里");
        assert_eq!(vm.focus().map(|f| f.row), Some(10), "光标从隐藏行收回到最近可见行");

        // 上下移动按显示顺序跳过被隐藏的行。
        assert!(vm.move_v(&mut a, 1, false));
        assert_eq!(vm.focus().unwrap().row, 30);
        assert!(!vm.move_v(&mut a, 1, false), "已是最后一个可见行");
        assert_eq!(vm.focus().unwrap().row, 30);

        // 上下文档：两个差异行各带上下 5 行（5..=15 与 25..=35，共 22 行）。
        assert!(vm.set_filter(&a, TextFilter::Context));
        assert_eq!(vm.display_total(), 22);
        assert!(
            vm.row_ids()
                .iter()
                .all(|r| (5..=15).contains(r) || (25..=35).contains(r)),
            "只留两段差异各自上下 5 行"
        );
        assert!(vm.cell(20, 0).is_none(), "两段之间被上下文过滤掉");

        // 相同档：40 - 2 = 38 行；焦点 30 被隐藏 → 收回到最近可见行 29。
        assert!(vm.set_filter(&a, TextFilter::Same));
        assert_eq!(vm.display_total(), 38);
        assert_eq!(vm.focus().map(|f| f.row), Some(29));

        // 回全部：光标留在 29；显示行恢复 40。
        assert!(vm.set_filter(&a, TextFilter::All));
        assert_eq!(vm.display_total(), 40);
        assert_eq!(vm.focus().map(|f| f.row), Some(29));

        // 编辑让差异行变回相同：差异档下该行消失，光标自动收回到下一个可见差异行。
        assert!(vm.set_filter(&a, TextFilter::Diff));
        vm.goto_row(&a, 10);
        assert_eq!(vm.focus().unwrap().row, 10);
        a.set_row(10, 1, "l10").unwrap();
        a.mark_version();
        assert!(vm.refresh(&a, [None, None]));
        assert_eq!(vm.display_total(), 1, "改回相同的行不再算差异");
        assert_eq!(vm.focus().map(|f| f.row), Some(30), "光标落到剩下的差异行");
    }

    /// 行间编辑回归（真实缺陷）：两文件行尾不同（CRLF/LF、会话开了忽略行尾），
    /// 在一处改过的行上回车劈行再撤销：
    /// - 对齐门面必须带着会话规则做重判/重配（否则同文异行尾的行会被判 Changed）；
    /// - 重判把锚点行收回 base 编码时不能丢锚点位（否则后续段边界算错、再重配把行弄乱）。
    #[test]
    fn split_row_then_undo_keeps_rules_and_anchors() {
        let d = std::env::temp_dir().join(format!("pc_split_undo_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let a_path = d.join("a.txt");
        let b_path = d.join("b.txt");
        // 左 CRLF、右 LF：ignore_eol=true 时同文行应判 Same
        std::fs::write(
            &a_path,
            b"<!DOCTYPE html>\r\n<html>\r\n<head>\r\n</head>\r\n",
        )
        .unwrap();
        std::fs::write(
            &b_path,
            b"<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n</head>\n",
        )
        .unwrap();
        let mut st = pc_core::Settings::default();
        st.text.ignore_eol = true;
        let row_at = |page: &mut TextPage, i: usize| -> (String, String, Kind) {
            page.view_with(|_vm, a| {
                let p = a.get_view(i, 1).rows[0].clone();
                (
                    p.a.map(|c| c.text).unwrap_or_default(),
                    p.b.map(|c| c.text).unwrap_or_default(),
                    p.kind,
                )
            })
            .unwrap()
        };
        let assert_restored = |tag: &str, page: &mut TextPage| {
            assert_eq!(page.view().total_rows(), 4, "{tag}: 总行数回到 4");
            let r0 = row_at(page, 0);
            let r1 = row_at(page, 1);
            let r2 = row_at(page, 2);
            let r3 = row_at(page, 3);
            assert_eq!(r0.2, Kind::Same, "{tag}: 第1行 Same");
            assert_eq!(r1.2, Kind::Changed, "{tag}: 第2行 Changed");
            assert_eq!((r2.0.as_str(), r2.1.as_str(), r2.2), ("<head>", "<head>", Kind::Same), "{tag}: 第3行同文异行尾仍应 Same");
            assert_eq!(r3.2, Kind::Same, "{tag}: 第4行 Same");
        };

        // ① 在改过的第 2 行中间劈开（`html| lang=...`）再撤销
        let mut page = TextPage::with_settings(&st);
        page.open(0, a_path.to_str().unwrap()).unwrap();
        page.open(1, b_path.to_str().unwrap()).unwrap();
        assert_restored("open", &mut page);
        page.edit(|vm, a| {
            vm.set_focus(Some(Focus { row: 1, side: 1, col: 5 }));
            assert!(vm.type_text(a, "\n"));
        });
        assert_eq!(page.view().total_rows(), 5, "劈行后多一行");
        assert_eq!(row_at(&mut page, 2).2, Kind::Only1, "新行仅右栏有内容");
        assert_eq!(row_at(&mut page, 3).2, Kind::Same, "下移的 <head> 仍 Same");
        page.edit(|vm, a| {
            assert!(vm.undo(a));
        });
        assert_restored("undo后", &mut page);
        // 重做再撤销一次：正反向都应成立
        page.edit(|vm, a| {
            assert!(vm.redo(a));
        });
        assert_eq!(page.view().total_rows(), 5, "redo 后重新劈开");
        assert_eq!(row_at(&mut page, 3).2, Kind::Same);
        page.edit(|vm, a| {
            assert!(vm.undo(a));
        });
        assert_restored("二次undo后", &mut page);

        // ② 在改过行行尾回车（整行保留 + 右侧多一空白行）再撤销
        let mut page2 = TextPage::with_settings(&st);
        page2.open(0, a_path.to_str().unwrap()).unwrap();
        page2.open(1, b_path.to_str().unwrap()).unwrap();
        page2.edit(|vm, a| {
            let len = vm.cell(1, 1).unwrap().text.len();
            vm.set_focus(Some(Focus { row: 1, side: 1, col: len }));
            assert!(vm.type_text(a, "\n"));
        });
        let after_split = page2.view().total_rows();
        assert!(after_split == 5 || after_split == 6, "行尾回车后至少多一行：{after_split}");
        page2.edit(|vm, a| {
            assert!(vm.undo(a));
        });
        assert_restored("行尾回车 undo后", &mut page2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 重配把行并掉（4→3）后撤销：不能按旧行下标重放逆操作（会改错行），
    /// 必须精确回到组前的 4 行（含空占位行），重做再精确回到 3 行。
    #[test]
    fn undo_after_realign_merge_restores_exact_rows() {
        let mut a = build(&["a", "c"], &["a", "b", "c"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        let nr = vm.insert_row_at(&mut a, 0, InsertWhere::After).unwrap();
        assert_eq!((nr, a.count_rows()), (1, 4));
        assert!(vm.begin_edit(&a));
        assert!(vm.input_text(&mut a, "b"));
        assert!(vm.flush(&mut a));
        assert_eq!(a.count_rows(), 3, "重配把插入行与对面 b 并回 3 行");
        for r in 0..3 {
            assert_eq!(vm.kind(r), Some(Kind::Same), "三行全 Same");
        }
        // 撤销「输入 b」这一组：回到插入空占位行之后（4 行：a / 空占位 / 右 b / c）
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 4, "撤销精确回到组前 4 行");
        assert_eq!(vm.kind(0), Some(Kind::Same));
        assert!(a.test_null_row(1), "新行回到两栏缺行的空占位");
        assert!(vm.cell(2, 0).is_none() && vm.cell(2, 1).is_some(), "原右栏 b 回到独立行");
        assert_eq!(vm.cell(2, 1).unwrap().text, "b");
        assert_eq!(vm.kind(3), Some(Kind::Same));
        // 重做：再并回 3 行全 Same
        assert!(vm.redo(&mut a));
        assert_eq!(a.count_rows(), 3);
        for r in 0..3 {
            assert_eq!(vm.kind(r), Some(Kind::Same));
        }
        // 再撤销两次：撤销输入 b、再撤销插行，恢复原始 3 行（a / 右 b / c）
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 4);
        assert!(vm.undo(&mut a));
        assert_eq!(a.count_rows(), 3);
        assert!(vm.cell(1, 0).is_none() && vm.cell(1, 1).is_some(), "原始：右栏 b 独立一行");
        assert!(!vm.can_undo());
    }

    mod find;

    /// TS-02：跨侧复制方向按鼠标落点所在栏，且只亮"与另一侧不同"的方向；
    /// 工具栏动态可用位 = 复制方向 + 有差异段 + 有选区。
    #[test]
    fn ts02_copy_and_toolbar_flags_follow_focus() {
        let mut a = build(&["a", "b"], &["a", "B"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert_eq!(vm.copy_flags(), (false, false), "没有光标 → 两个方向都不可用");

        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        assert_eq!(vm.copy_flags(), (false, true), "光标在左栏且该行不同 → 只亮复制到右侧");
        vm.set_focus(Some(Focus { row: 1, side: 1, col: 0 }));
        assert_eq!(vm.copy_flags(), (true, false), "光标在右栏且该行不同 → 只亮复制到左侧");
        vm.set_focus(Some(Focus { row: 0, side: 0, col: 0 }));
        assert_eq!(vm.copy_flags(), (false, false), "两侧相同 → 两个方向都不可用");

        vm.set_focus(Some(Focus { row: 1, side: 0, col: 0 }));
        let (cl, cr, nav, sel) = vm.toolbar_flags();
        assert!(!cl && cr, "复制方向位与 copy_flags 同口径");
        assert!(nav, "有差异段 → 上/下一差异可用");
        assert!(!sel, "没有选区 → 剪切/复制不可用");
        vm.set_selection(Some(Selection { side: 0, anchor: (0, 0), head: (0, 1) }));
        assert!(vm.toolbar_flags().3, "有选区 → 剪切/复制可用");
    }

    /// 差异/上下文过滤下导航条滑块框跟当前差异段（V2 成熟实现移植）：
    /// 1% / 50% / 80% 三处差异，滚到第二段时滑块框中心应在 50 附近，不再停在 1%~2%。
    #[test]
    fn filtered_nav_slider_follows_viewed_diff_band() {
        let la: Vec<String> = (0..100).map(|i| format!("line {i:03}")).collect();
        let lb: Vec<String> = (0..100)
            .map(|i| {
                if matches!(i, 10 | 50 | 80) {
                    format!("line {i:03} changed")
                } else {
                    format!("line {i:03}")
                }
            })
            .collect();
        let ar: Vec<&str> = la.iter().map(|s| s.as_str()).collect();
        let br: Vec<&str> = lb.iter().map(|s| s.as_str()).collect();
        let mut a = build(&ar, &br);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        let vp = 12usize;
        vm.set_viewport_rows(vp);
        assert_eq!(vm.filtered_nav_slider(vp), None, "全部模式按显示比例，不走本函数");
        assert!(vm.set_filter(&a, TextFilter::Diff));
        assert_eq!(vm.display_total(), 3, "差异档只剩 3 条改过行");
        let (c0, _) = vm.filtered_nav_slider(vp).unwrap();
        assert!((c0 - 10.0).abs() <= 1.5, "第 1 段：center={c0}");
        vm.scroll_to(&a, 1);
        let (c1, _) = vm.filtered_nav_slider(vp).unwrap();
        assert!((c1 - 50.0).abs() <= 1.5, "第 2 段：center={c1}");
        vm.scroll_to(&a, 2);
        let (c2, _) = vm.filtered_nav_slider(vp).unwrap();
        assert!((c2 - 80.0).abs() <= 1.5, "第 3 段：center={c2}");
        // 上下文过滤：点击导航到中间段 → current_band 在镜头里时滑块对它
        assert!(vm.set_filter(&a, TextFilter::Context));
        let hit = vm.click_nav(&a, 0.5).expect("点击定位到行");
        assert!(hit > 0);
        if let Some(cb) = vm.current_band() {
            let band = vm.nav().unwrap().bands[cb].clone();
            let (c, _) = vm.filtered_nav_slider(vp).unwrap();
            assert!(
                (c - (band.from + band.to) as f32 / 2.0).abs() < 1.0,
                "点击段优先：center={c} band={band:?}"
            );
            // 滚远使点击段离开镜头：改按「顶行 + 6 行」所在段
            let far = vm.display_total().saturating_sub(1);
            vm.scroll_to(&a, far);
            let (cf, _) = vm.filtered_nav_slider(vp).unwrap();
            assert!(
                (cf - (band.from + band.to) as f32 / 2.0).abs() > 5.0,
                "点击段滚出镜头后滑块应跟新视野：center={cf}"
            );
        }
    }
