use super::*;

    // ============================================================ E5：查找（文本页，当前块）

    /// E5：命中表全留（不只窗里的）；第一个命中在窗外 → 重取一窗带进来 + 光标/选区落命中。
    #[test]
    fn find_keeps_all_hits_and_reveals_first_when_outside_window() {
        let mut lines: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        lines[20] = "needle".into();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_want(&a, 10); // 窗只看 0..10
        assert_eq!(vm.base(), 0);

        assert!(vm.find(&a, 0, "needle"));
        let st = vm.find_state().unwrap();
        assert_eq!(st.count(), 1, "整块命中表全留");
        assert_eq!(st.hits[0].row, 20);
        assert_eq!(st.hits[0].cols, vec![(0, 6)], "字节区间");
        assert_eq!(vm.base(), 17, "命中在窗外 → reveal 重取一窗（上留 3 行）");
        assert_eq!(vm.focus().unwrap(), Focus { row: 20, side: 0, col: 0 });
        let sel = vm.selection().unwrap();
        assert_eq!((sel.side, sel.anchor, sel.head), (0, (20, 0), (20, 6)), "选区覆盖命中");
        assert_eq!(
            vm.find_state().unwrap().hits_in_window(vm.base(), vm.rows().len()).count(),
            1
        );
    }

    /// E5：多条命中跨窗：**只画窗里的**；上/下一个跨行绕回；窗外命中重取带进来。
    #[test]
    fn find_navigates_across_window_and_wraps() {
        let mut lines: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        lines[2] = "needle A".into();
        lines[20] = "xx needle yy".into();
        lines[25] = "needle B".into();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        vm.set_want(&a, 5); // 窗只看 0..5

        assert!(vm.find(&a, 0, "needle"));
        {
            let st = vm.find_state().unwrap();
            assert_eq!(st.hits.iter().map(|h| h.row).collect::<Vec<_>>(), vec![2, 20, 25]);
            assert_eq!((st.cur, st.count()), (0, 3));
            assert_eq!(st.hits_in_window(0, 5).count(), 1, "只画窗里的命中");
            assert_eq!(st.hit_cols(20).unwrap(), &[(3usize, 9usize)], "行内列是字节区间");
            assert_eq!(st.hit_cols(5), None, "这行没命中");
        }
        assert_eq!(vm.base(), 0, "首个命中按整块视角定位：从它前面 3 行起（row2 → 到顶就停 0）");
        assert_eq!(vm.focus().unwrap(), Focus { row: 2, side: 0, col: 0 });
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((2, 0), (2, 6)));

        // 下一个：在窗外 → 重取一窗把它带进来
        assert!(vm.find_next(&a));
        assert_eq!(vm.find_state().unwrap().cur, 1);
        assert_eq!(vm.base(), 17);
        assert_eq!(vm.focus().unwrap(), Focus { row: 20, side: 0, col: 3 });
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((20, 3), (20, 9)));
        assert_eq!(vm.find_state().unwrap().hits_in_window(vm.base(), vm.rows().len()).count(), 1);

        assert!(vm.find_next(&a));
        assert_eq!(vm.find_state().unwrap().cur, 2);
        assert_eq!(vm.focus().unwrap().row, 25);
        assert_eq!(vm.base(), 22);

        // 到底绕回第一个
        assert!(vm.find_next(&a));
        assert_eq!(vm.find_state().unwrap().cur, 0);
        assert_eq!(vm.focus().unwrap().row, 2);
        assert_eq!(vm.base(), 0);

        // 上一个：绕回最后一个
        assert!(vm.find_prev(&a));
        assert_eq!(vm.find_state().unwrap().cur, 2);
        assert_eq!(vm.focus().unwrap().row, 25);
    }

    /// E5（2026-12-15 下午搭档纠正）：命中**在窗口里就不换窗**——不在镜头里只滚镜头，
    /// 在镜头里就连镜头也不动；命中**在窗口外**才 `reveal` 换窗（起点 = 命中前 3 行，want 不变）。
    #[test]
    fn find_positions_from_window_and_camera() {
        let mut lines: Vec<String> = (0..40).map(|i| format!("l{i}")).collect();
        lines[20] = "needle".into();
        let refs: Vec<&str> = lines.iter().map(|s| s.as_str()).collect();
        let a = build(&refs, &refs);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        // ① 命中在窗口里、也在镜头里（默认镜头 = 整窗）：**不换窗、不滚**
        assert_eq!(vm.visible(), (0, 300));
        assert!(vm.row(20).is_some(), "命中行原本就在窗里");
        assert!(vm.find(&a, 0, "needle"));
        assert_eq!(vm.base(), 0, "命中在窗口里：不换窗");
        assert_eq!(vm.view_top(), 0, "命中在镜头里：连镜头也不滚");
        assert_eq!(vm.visible(), (0, 300), "want 不动");
        assert_eq!(vm.focus().unwrap(), Focus { row: 20, side: 0, col: 0 });
        let sel = vm.selection().unwrap();
        assert_eq!((sel.anchor, sel.head), ((20, 0), (20, 6)));

        // ② 镜头只有 10 行：命中在窗口里但不在镜头里 → 不换窗，只滚镜头到命中前 3 行
        let mut vm2 = ViewManager::new();
        vm2.refresh(&a, [None, None]);
        vm2.set_viewport_rows(10);
        assert_eq!((vm2.base(), vm2.view_top()), (0, 0));
        assert!(vm2.find(&a, 0, "needle"));
        assert_eq!(vm2.base(), 0, "在窗口里就不换窗");
        assert_eq!(vm2.view_top(), 17, "只滚镜头：命中前 3 行起（20 - 3）");
        assert!(vm2.in_camera(20));
        assert_eq!(vm2.focus().unwrap(), Focus { row: 20, side: 0, col: 0 });
        // 再提交一次：命中已在镜头里 → 镜头不动
        assert!(vm2.find(&a, 0, "needle"));
        assert_eq!(vm2.view_top(), 17, "已在镜头里：不滚");
        assert_eq!(vm2.base(), 0);

        // ③ 命中贴近文件头且本来就在镜头里：不动
        let mut lines2: Vec<String> = (0..10).map(|i| format!("m{i}")).collect();
        lines2[1] = "needle".into();
        let refs2: Vec<&str> = lines2.iter().map(|s| s.as_str()).collect();
        let b = build(&refs2, &refs2);
        let mut vm_b = ViewManager::new();
        vm_b.refresh(&b, [None, None]);
        vm_b.set_viewport_rows(10);
        assert!(vm_b.find(&b, 0, "needle"));
        assert_eq!((vm_b.base(), vm_b.view_top()), (0, 0), "row1 已在镜头里：不动");

        // ④ 上/下一个：在窗口里只滚镜头（不换窗）；出窗才换窗
        let mut lines3: Vec<String> = (0..40).map(|i| format!("n{i}")).collect();
        lines3[2] = "hit x".into();
        lines3[20] = "hit y".into();
        let refs3: Vec<&str> = lines3.iter().map(|s| s.as_str()).collect();
        let c = build(&refs3, &refs3);
        let mut vm3 = ViewManager::new();
        vm3.refresh(&c, [None, None]);
        vm3.set_viewport_rows(10);
        assert!(vm3.find(&c, 0, "hit"));
        assert_eq!((vm3.base(), vm3.view_top(), vm3.focus().unwrap().row), (0, 0, 2));
        assert!(vm3.find_next(&c));
        assert_eq!(vm3.find_state().unwrap().cur, 1);
        assert_eq!(vm3.base(), 0, "下一个在窗口里：不换窗");
        assert_eq!(vm3.view_top(), 17, "不在镜头里 → 滚镜头到 20 - 3");
        assert_eq!(vm3.focus().unwrap().row, 20);
        assert_eq!(vm3.selection().unwrap().anchor, (20, 0));
        // 绕回 2：仍在窗口里，在镜头上方 → 只滚镜头（不换窗）
        assert!(vm3.find_next(&c));
        assert_eq!((vm3.base(), vm3.view_top(), vm3.focus().unwrap().row), (0, 0, 2));

        // ⑤ 命中在窗口外（want=10 小窗）：reveal 换窗（起点 = row-3），镜头对齐新窗首行
        let mut lines5: Vec<String> = (0..40).map(|i| format!("p{i}")).collect();
        lines5[0] = "hit a".into();
        lines5[20] = "hit b".into();
        let refs5: Vec<&str> = lines5.iter().map(|s| s.as_str()).collect();
        let d = build(&refs5, &refs5);
        let mut vm6 = ViewManager::new();
        vm6.refresh(&d, [None, None]);
        vm6.set_viewport_rows(5);
        vm6.set_want(&d, 10);
        assert!(vm6.find(&d, 0, "hit"));
        assert_eq!((vm6.base(), vm6.view_top(), vm6.focus().unwrap().row), (0, 0, 0));
        assert!(vm6.find_next(&d));
        assert_eq!(vm6.base(), 17, "在窗口外 → reveal 换窗：起点 20 - 3");
        assert_eq!(vm6.view_top(), 17, "换窗后镜头对齐新窗首行");
        assert_eq!(vm6.visible(), (17, 10), "换窗不拉长 want");
        assert_eq!(vm6.focus().unwrap().row, 20);
    }

    /// E5：编辑后 `rev` 变 → 旧命中表**作废**（清高亮、不拿旧下标打新表）；查询留着，
    /// "下一个"用存的查询重跑 `Find`（编辑后的字也参与）。
    #[test]
    fn find_hits_invalidated_on_edit_and_rerun_on_next() {
        let mut a = build(&["needle", "b"], &["needle", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);
        assert!(vm.find(&a, 0, "needle"));
        assert_eq!(vm.find_state().unwrap().count(), 1);

        assert!(vm.set_row_text(&mut a, 1, 0, "changed")); // 编辑别处 → rev+1
        {
            let st = vm.find_state().unwrap();
            assert_eq!(st.count(), 0, "编辑后旧命中表作废");
            assert_eq!(st.pat, "needle", "查询还留着");
        }
        assert!(vm.find_next(&a), "按下一个 → 用存的查询重跑");
        assert_eq!(vm.find_state().unwrap().count(), 1);
        assert_eq!(vm.find_state().unwrap().hits[0].row, 0);

        // 改出一个新命中：重跑后的命中表里是编辑后的字
        assert!(vm.set_row_text(&mut a, 1, 0, "another needle"));
        assert_eq!(vm.find_state().unwrap().count(), 0, "rev 变又作废");
        assert!(vm.find_next(&a));
        let st = vm.find_state().unwrap();
        assert_eq!(st.hits.len(), 2);
        assert_eq!(st.hits[1], Hit { row: 1, cols: vec![(8, 14)] }, "编辑后的字命中（字节偏移 8..14）");
    }

    /// E5：空串不查找；没命中 → false 但查找态记着 0 条；关闭清态。
    #[test]
    fn find_empty_pattern_and_no_hits() {
        let a = build(&["a", "b"], &["a", "b"]);
        let mut vm = ViewManager::new();
        vm.refresh(&a, [None, None]);

        assert!(!vm.find(&a, 0, ""), "空串不查找");
        assert!(vm.find_state().is_none());

        assert!(!vm.find(&a, 0, "zzz"), "没命中 → false");
        let st = vm.find_state().unwrap();
        assert_eq!(st.count(), 0, "查找态记着 0 条");
        assert_eq!(st.pat, "zzz");
        assert!(st.hits_in_window(vm.base(), vm.rows().len()).next().is_none());
        assert!(!vm.find_next(&a), "没命中：下一个还是 false");
        assert!(!vm.find_prev(&a));

        vm.find_close();
        assert!(vm.find_state().is_none(), "关闭清态");
        assert!(!vm.find_next(&a), "没查找态时下一个 false");
    }
