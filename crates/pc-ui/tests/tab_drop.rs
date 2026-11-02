//! 标签拖拽的落点计算。
//!
//! 为什么单独测：**拖拽在自动化环境里合成不出来**（要按住、移动、松手三步），
//! 而这里出过一个很典型的错：老判据是"光标越过谁的左边界"，于是
//! 向左挪动要拖满**一整个**标签宽度，第二个标签永远挪不到最左
//! （最左那个标签的左边界就在 0，光标越不过去）。
//! "拖到哪"是纯算术，钉在这里比靠手拖靠谱。

use pc_ui::Shell;

/// 三个等宽标签，间距忽略：左边界 0 / 100 / 200，宽 100。
fn three() -> Vec<(f32, f32)> {
    vec![(0.0, 100.0), (100.0, 100.0), (200.0, 100.0)]
}

#[test]
fn no_move_keeps_the_original_slot() {
    // 光标就在按下处（标签中点）：谁都不该动。
    for from in 0..3 {
        let b = three();
        let start = b[from].0 + 50.0;
        assert_eq!(Shell::drop_target(&b, from, start, start), from, "原位");
    }
}

#[test]
fn half_a_tab_to_the_left_swaps_with_the_left_neighbour() {
    // 抓住标签中点（150）往左拖。被拖标签的左边缘 = 光标 − 50，
    // 越过左邻居的中点（50）就换位 —— 也就是光标拖过 100 的时候。
    let b = three();
    assert_eq!(Shell::drop_target(&b, 1, 150.0, 40.0), 0, "拖过一半");
    assert_eq!(Shell::drop_target(&b, 1, 150.0, 90.0), 0, "刚到一半就换");
    // 光标 110 → 左边缘 60，还没越过 50 → 不动（要拖的是**半格**，不是蹭一下）。
    assert_eq!(Shell::drop_target(&b, 1, 150.0, 110.0), 1, "不到一半不换");
}

#[test]
fn second_tab_can_reach_the_leftmost_slot() {
    // 这正是原来做不到的那条：老判据要 `x < lefts[0]`（= 0）才能到最左，
    // 光标得跑到标签条外面去。现在越过第一个标签中点就够了。
    let b = three();
    assert_eq!(Shell::drop_target(&b, 1, 150.0, 49.0), 0);
    // 第三个也能一路挪到最左。
    assert_eq!(Shell::drop_target(&b, 2, 250.0, 49.0), 0);
    // 中间那一格也能落（越过第一个中点、但没越过第二个中点）。
    assert_eq!(Shell::drop_target(&b, 2, 250.0, 149.0), 1);
}

#[test]
fn half_a_tab_to_the_right_moves_one_slot_right() {
    // 左右对称：右边缘越过右邻居中点（150）就换位。
    let b = three();
    assert_eq!(Shell::drop_target(&b, 0, 50.0, 160.0), 1);
    // 没越过（右边缘 140 < 150）→ 不动。
    assert_eq!(Shell::drop_target(&b, 0, 50.0, 40.0), 0);
    // 一路到最右。
    assert_eq!(Shell::drop_target(&b, 0, 50.0, 999.0), 2);
}

#[test]
fn uneven_widths_use_real_centres_not_assumed_columns() {
    // 名字长短不一：宽 200 / 60 / 120。按"等宽"算会插错格子。
    let b = vec![(0.0, 200.0), (200.0, 60.0), (260.0, 120.0)];
    // 第二个（中点 230，宽 60，抓中点心 → 左边缘 = 光标 − 30）。
    // 第一个中点 100：左边缘越过它（光标 < 130）就到 0。
    assert_eq!(Shell::drop_target(&b, 1, 230.0, 90.0), 0);
    // 光标 135 → 左边缘 105 > 100 → 还没越过 → 原地。
    assert_eq!(Shell::drop_target(&b, 1, 230.0, 135.0), 1);
    // 第二个往右：右边缘 = 光标 + (230-200)=+30；第三个中点 320 →
    // 光标 300 时右边缘 330 > 320 → 换过去。
    assert_eq!(Shell::drop_target(&b, 1, 230.0, 300.0), 2);
}

#[test]
fn missing_geometry_keeps_the_tab_where_it_is() {
    // 首帧还没采到边界：不能瞎算出一个位置把标签甩走。
    let empty: Vec<(f32, f32)> = Vec::new();
    assert_eq!(Shell::drop_target(&empty, 1, 0.0, 0.0), 1);
    // from 越界（几何比栈少一条）同样原地。
    let b = three();
    assert_eq!(Shell::drop_target(&b, 7, 0.0, 500.0), 7);
}

#[test]
fn grab_offset_is_respected() {
    // 抓住标签的右边沿再拖：判定按"标签左边缘"算，不是按光标，
    // 所以按住右边沿往左拖，要拖得更远才换位（与手感一致）。
    let b = three();
    let start = b[1].0 + 95.0; // 按在第二个标签的右边缘附近
    // 光标 150 → 拖出来的左边缘 = 150 − 95 = 55，还在第一个中点（50）右边 → 不动。
    assert_eq!(Shell::drop_target(&b, 1, start, 150.0), 1);
    // 光标 140 → 左边缘 45 → 越过中点 → 换到 0。
    assert_eq!(Shell::drop_target(&b, 1, start, 140.0), 0);
}
