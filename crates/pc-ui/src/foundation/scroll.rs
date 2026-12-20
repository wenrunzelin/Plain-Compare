//! 自绘竖直滚动条（可拖动）。
//!
//! gpui 只给 `Overflow::Scroll` 留出滚动能力，**不画滚动条**——所以要自己画一条
//! 轨道 + 一个滑块。这里只有一处实现，会话树、编辑窗正文、多行输入框、字体下拉共用：
//! 两处各写一遍的结果一定是"一个 4px 一个 6px、一个跟着滚一个不跟"。
//!
//! 四条几何口径（都是踩过坑才定下来的）：
//!
//! 1. **可视高度 = 内容高 − 还能滚多少**，不用 `bounds()`。`bounds` 是上一帧
//!    paint 才写进来的，和这一帧的 `max_offset` 不同步，算出来的滑块会偏短
//!    （实测 147px，应为 196px）——滑块偏短等于骗用户"下面还有更多"。
//! 2. **没有溢出时返回 `None`**：一条永远满格的滚动条只会占位置。
//! 3. 滑块高度夹一个下限（两个字号），否则几千行时薄成一条看不清的线。
//! 4. **拖动走窗口级监听**（`Window::on_mouse_event`），不挂元素级 `on_mouse_move`。
//!    元素级只在鼠标停在那 6px 轨道上时才收得到事件——一横向甩出去就断线，
//!    手感是"拖两下卡住"。窗口级监听在整个窗口范围都收得到，拖出轨道也不断。
//!    代价：窗口级监听拿不到 `Context<Self>`，所以拖动状态 [`DragState`]
//!    必须由调用方持有、用 `Rc` 共享。

use std::cell::Cell;
use std::rc::Rc;

use gpui::*;
use pc_core::Role;

use crate::Theme;

/// 一次拖动的起点快照。
///
/// 存"按下时的鼠标 y + 当时的滚动偏移"而不是"鼠标 y 对应的内容坐标"：
/// 前者只要一次减法就能算出新偏移，后者在拖动中途内容高变化（滚动条变长/变短）时
/// 会算飞。
#[derive(Clone, Copy)]
struct Grab {
    /// 按下时鼠标在**窗口**里的 y。
    y0: f32,
    /// 按下那一刻的滚动偏移（负数，越往下越负）。
    off0: f32,
    /// 轨道可走距离 = 视口高 − 滑块高。
    travel: f32,
    /// 这次最多能滚多少。
    max_off: f32,
}

/// 滚动条的拖动状态。**一条滚动条一份**，由调用方持有。
///
/// 不能做成"每条滚动条一个全局态"：同一窗口里两条滚动条共享一份状态，
/// 拖一条另一条跟着动——字体下拉那两处就是这么发现的。
pub struct DragState {
    grab: Cell<Option<Grab>>,
}

impl DragState {
    /// 建一个可以跨帧、跨闭包共享的拖动状态。
    pub fn shared() -> Rc<Self> {
        Rc::new(Self {
            grab: Cell::new(None),
        })
    }

    /// 有没有正在拖（判据脚本要能看到"拖住了"）。
    pub fn active(&self) -> bool {
        self.grab.get().is_some()
    }
}

/// 一条竖直滚动条；`content_h` 是内容总高。没有溢出时返回 `None`。
///
/// - `drag`：拖动状态，调用方持有（同一条滚动条每帧都传同一份）。
/// - `view`：拖动时要重绘谁（窗口级监听拿不到 `Context`，只能按 id 通知）。
pub fn v_scroll_bar(
    handle: &ScrollHandle,
    content_h: f32,
    theme: Theme,
    small: f32,
    drag: &Rc<DragState>,
    view: EntityId,
) -> Option<AnyElement> {
    let max_off: f32 = handle.max_offset().height.into();
    let viewport_h = content_h - max_off;
    if max_off <= 0.0 || viewport_h <= 0.0 {
        // 拖到一半内容变短、滚动条消失时，别把"正在拖"留着：
        // 下一帧它再出现，鼠标一动就会莫名其妙自己滚。
        drag.grab.set(None);
        return None;
    }
    let thumb_h = thumb_height(viewport_h, content_h, small);
    let offset: f32 = handle.offset().y.into();
    let ratio = (-offset / max_off).clamp(0.0, 1.0);
    let thumb_top = (viewport_h - thumb_h) * ratio;

    // 按下：点滑块 = 直接拖；点轨道 = 先把滑块挪过去再拖（标准手感）。
    // 两种都要记快照——记的是"按下这一刻"，之后的位移全靠差量。
    let down = {
        let handle = handle.clone();
        let drag = drag.clone();
        move |ev: &MouseDownEvent, _w: &mut Window, cx: &mut App| {
            let max_off: f32 = handle.max_offset().height.into();
            let viewport_h = content_h - max_off;
            if max_off <= 0.0 || viewport_h <= 0.0 {
                return;
            }
            let thumb_h = thumb_height(viewport_h, content_h, small);
            let travel = (viewport_h - thumb_h).max(0.0);
            let y = f32::from(ev.position.y) - f32::from(handle.bounds().top());
            let cur: f32 = handle.offset().y.into();
            let cur_top = if max_off > 0.0 {
                travel * (-cur / max_off).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let off = if y >= cur_top && y <= cur_top + thumb_h {
                // 点在自己身上：原地握住，不许跳——跳了用户会以为滑块飞了。
                cur
            } else {
                let r = ((y - thumb_h * 0.5) / travel.max(1.0)).clamp(0.0, 1.0);
                -r * max_off
            };
            handle.set_offset(point(handle.offset().x, px(off)));
            drag.grab.set(Some(Grab {
                y0: f32::from(ev.position.y),
                off0: off,
                travel,
                max_off,
            }));
            cx.notify(view);
            // 滚动条盖在内容上：不拦一道，下面的行会跟着"被点中"（输入框还会把光标甩到末尾）。
            cx.stop_propagation();
        }
    };

    Some(
        DragBarElement {
            handle: handle.clone(),
            drag: drag.clone(),
            view,
            inner: Some(
                div()
                    .relative()
                    .flex_none()
                    // 轨道比滑块宽 2 倍：4px 的轨道在深色主题下几乎看不见，
                    // 滑块本身也才 4px，用户看到的就是一条细线。
                    .w(px(6.0))  // g8-ok: 滚动条宽 6px：图形尺寸
                    .h_full()
                    .rounded_full()
                    // 轨道用 `Divider` 而不是 `SurfaceAlt`：`SurfaceAlt` 跟输入框、
                    // 会话树的底色是同一个值，轨道等于没画——用户只看到一截悬空的滑块。
                    .bg(rgb(theme.color(Role::Divider)))
                    // 点击区放宽到整条轨道：6px 的细条点起来太费劲。
                    .on_mouse_down(MouseButton::Left, down)
                    .child(
                        div()
                            .absolute()
                            .top(px(thumb_top))
                            .left(px(1.0))
                            .w(px(4.0))  // g8-ok: 滚动条滑块宽 4px
                            .h(px(thumb_h))
                            .rounded_full()
                            .bg(rgb(theme.color(Role::TextDisabled))),
                    )
                    .into_any_element(),
            ),
        }
        .into_any_element(),
    )
}

fn thumb_height(viewport_h: f32, content_h: f32, small: f32) -> f32 {
    (viewport_h * viewport_h / content_h)
        .max(small * 2.0)
        .min(viewport_h)
}

/// 把「画自己」与「登记窗口级拖动监听」缝在一起的那一层。
///
/// `Window::on_mouse_event` 与 `handle_input` 一样，只能在 paint 阶段调
/// （内部有 `debug_assert_paint`），而 `render` 只构造元素——所以真正的挂点在
/// `Element::paint`。
struct DragBarElement {
    handle: ScrollHandle,
    drag: Rc<DragState>,
    view: EntityId,
    /// `Option` 是为了在 `request_layout` 里交出去（`AnyElement` 不实现 `Clone`）。
    inner: Option<AnyElement>,
}

impl IntoElement for DragBarElement {
    type Element = Self;
    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for DragBarElement {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut inner = self.inner.take().expect("DragBarElement 只能画一次");
        let layout_id = inner.request_layout(window, cx);
        (layout_id, inner)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        inner.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        inner: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        inner.paint(window, cx);

        // 只认冒泡阶段：窗口级监听在捕获和冒泡**各收一次**，
        // 不判阶段就会一次移动算两遍（拖动距离翻倍，实测手感是"滑块跑得比鼠标快"）。
        let handle = self.handle.clone();
        let drag = self.drag.clone();
        let view = self.view;
        window.on_mouse_event(
            move |ev: &MouseMoveEvent, phase: DispatchPhase, _w: &mut Window, cx: &mut App| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let Some(g) = drag.grab.get() else {
                    return;
                };
                // 松手消息可能被别的监听吃掉（或拖动中途焦点跳走），
                // 这里按"按钮还按着吗"再确认一次——不确认就会粘住。
                if !ev.dragging() {
                    drag.grab.set(None);
                    return;
                }
                let dy = f32::from(ev.position.y) - g.y0;
                let ratio = if g.travel > 0.5 {
                    (dy / g.travel).clamp(-1.0, 1.0)
                } else {
                    0.0
                };
                // 往下拖 = 偏移更负。
                let off = (g.off0 - ratio * g.max_off).clamp(-g.max_off, 0.0);
                handle.set_offset(point(handle.offset().x, px(off)));
                cx.notify(view);
            },
        );

        let drag = self.drag.clone();
        window.on_mouse_event(
            move |ev: &MouseUpEvent, phase: DispatchPhase, _w: &mut Window, _cx: &mut App| {
                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                    drag.grab.set(None);
                }
            },
        );
    }
}

/// 用 `ScrollHandle` 记下的**首末子项布局**量内容总高。
///
/// 带 `track_scroll` 的 div 会把每个直接子元素的 `layout_bounds` 记进
/// `child_bounds`（源码里那条分支只填这个，不回调 `on_children_prepainted`），
/// 所以"末项底 − 首项顶"就是内容高，且不受当前滚动位置影响。
/// 量不到（还没布局过）时返回 0，调用方自己决定退回什么值。
pub fn measured_content_h(handle: &ScrollHandle, count: usize) -> f32 {
    let first = handle.bounds_for_item(0);
    let last = if count > 1 {
        handle.bounds_for_item(count - 1)
    } else {
        None
    };
    match (first, last) {
        (Some(f), Some(l)) => (f32::from(l.bottom()) - f32::from(f.top())).max(0.0),
        (Some(f), None) => f32::from(f.size.height),
        _ => 0.0,
    }
}

/// 首帧量不到几何（`max_offset` 还是 0）时，补**一帧**重绘。
///
/// 不补的话，滚动条要等到别的什么触发重绘才出现——用户看到的就是"没有滚动条"。
/// `Cell` 保证只补一次，不会自我循环（`defer` 里的 `App::notify` 会再进来一遍）。
pub fn repaint_once<T: 'static>(flag: &Cell<bool>, cx: &mut Context<T>) {
    if !flag.get() {
        flag.set(true);
        let id = cx.entity().entity_id();
        cx.defer(move |app| app.notify(id));
    }
}
