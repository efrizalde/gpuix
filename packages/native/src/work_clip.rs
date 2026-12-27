//! Work history keeps a few screens mounted for reversals. Always lay them
//! out, but only paint rows near the current clip. The page itself still
//! reports its bounds, even on the frame of a large jump.
use crate::renderer::BuildCtx;
use gpui::{
    px, AnyElement, App, Bounds, Element, FocusHandle, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window,
};

pub(crate) fn can_clip(ctx: &BuildCtx, window: &Window, cx: &App) -> bool {
    if window.is_a11y_active()
        || window.is_inspector_picking(cx)
        || cx.has_active_drag()
        || window.captured_hitbox().is_some()
    {
        return false;
    }
    let selection = ctx.selection.lock();
    !selection.is_active() && !selection.is_pending() && !selection.is_dragging()
}

// Only host containers have a predictable focus order. Leave editors,
// nested pages, portals and other custom controls on the normal path.
fn collect_focus(id: u64, ctx: &BuildCtx, window: &Window, handles: &mut Vec<FocusHandle>) -> bool {
    let Some(el) = ctx.tree.elements.get(&id) else {
        return false;
    };
    if !matches!(el.element_type.as_str(), "div" | "text" | "svg" | "img")
        || el.custom_props().contains_key("clipWorkPage")
        || el.style.as_ref().is_some_and(|s| {
            s.display.as_deref() == Some("none") || s.visibility.as_deref() == Some("hidden")
        })
    {
        return false;
    }
    if let Some(handle) = ctx.focus_handles.get(&id) {
        if handle.is_focused(window) || !matches!(el.element_type.as_str(), "div" | "text") {
            return false;
        }
        handles.push(handle.clone());
    }
    el.children
        .iter()
        .all(|&id| collect_focus(id, ctx, window, handles))
}

pub(crate) fn wrap(child: AnyElement, id: u64, ctx: &BuildCtx, window: &Window) -> AnyElement {
    let mut handles = Vec::new();
    if !collect_focus(id, ctx, window, &mut handles) {
        return child;
    }
    WorkRow { child, handles }.into_any_element()
}

struct WorkRow {
    child: AnyElement,
    handles: Vec<FocusHandle>,
}

impl IntoElement for WorkRow {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for WorkRow {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        // Leave room for connector strokes and the row entrance animation.
        let mask = window.content_mask().bounds;
        let guard = px(96.);
        if bounds.bottom() < mask.top() - guard || bounds.top() > mask.bottom() + guard {
            return false;
        }
        self.child.prepaint(window, cx);
        true
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *visible {
            self.child.paint(window, cx);
        } else {
            for handle in &self.handles {
                window.register_clipped_tab_stop(handle);
            }
        }
    }
}
