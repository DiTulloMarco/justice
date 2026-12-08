//! Regions: the parts of the window that render on their own (`docs/gpui.md`).
//!
//! GPUI lays out and paints a view again only when that view is notified, as long as it is
//! drawn through [`AnyView::cached`]. Every region of the window is such a view. The workspace
//! owns the state and renders only the chrome around the regions; on each of its renders it
//! hands every region its props, and a region re-renders only when they differ from the last
//! ones. A panel drag or a moving playhead therefore costs the chrome and whatever actually
//! changed, not the whole window.
//!
//! Regions never read the workspace while rendering: GPUI would then re-render them on every
//! workspace notification. Interaction goes the other way, through [`WorkspaceHandle`].

use crate::{
    app::Workspace,
    theme::{self, Theme},
};
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, IntoElement, Render, StyleRefinement,
    WeakEntity, Window,
};
use justice_core::Project;
use std::sync::Arc;

/// What a region shows. Equal props mean the previous frame's layout and paint are reused.
pub(crate) trait Props: PartialEq + 'static {
    /// Builds the region's elements. The root element should fill the region.
    fn render(
        &self,
        t: &Theme,
        ws: &WorkspaceHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement;
}

/// A cached region of the window showing `P`.
pub(crate) struct Region<P: Props> {
    props: P,
    ws: WorkspaceHandle,
}

impl<P: Props> Region<P> {
    pub(crate) fn new(props: P, ws: WorkspaceHandle, cx: &mut Context<'_, Self>) -> Self {
        // Theme changes reach every region; nothing else re-renders one but new props.
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self { props, ws }
    }

    /// Takes new props, re-rendering only if they differ.
    pub(crate) fn set(&mut self, props: P, cx: &mut Context<'_, Self>) {
        if self.props != props {
            self.props = props;
            cx.notify();
        }
    }
}

impl<P: Props> Render for Region<P> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = theme::active(cx).clone();
        self.props.render(&t, &self.ws, window, cx)
    }
}

/// Creates a region entity.
pub(crate) fn new_region<P: Props>(
    props: P,
    ws: &WorkspaceHandle,
    cx: &mut App,
) -> Entity<Region<P>> {
    let ws = ws.clone();
    cx.new(|cx| Region::new(props, ws, cx))
}

/// Hands a region new props.
pub(crate) fn update_region<P: Props>(region: &Entity<Region<P>>, props: P, cx: &mut App) {
    region.update(cx, |region, cx| region.set(props, cx));
}

/// The element that draws a region from its cache. `style` sizes it inside its parent.
pub(crate) fn cached<V: Render>(view: &Entity<V>, style: StyleRefinement) -> AnyElement {
    AnyView::from(view.clone()).cached(style).into_any_element()
}

/// A way back to the workspace for listeners inside regions.
#[derive(Clone)]
pub(crate) struct WorkspaceHandle(WeakEntity<Workspace>);

impl WorkspaceHandle {
    pub(crate) fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self(workspace)
    }

    /// Like `cx.listener`, for elements that may live in any view: runs `f` on the workspace.
    pub(crate) fn listener<E: ?Sized>(
        &self,
        f: impl Fn(&mut Workspace, &E, &mut Window, &mut Context<'_, Workspace>) + 'static,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let workspace = self.0.clone();
        move |event, window, cx| {
            workspace
                .update(cx, |this, cx| f(this, event, window, cx))
                .ok();
        }
    }
}

/// The project as props: compared by revision, which the workspace bumps on every change.
#[derive(Clone)]
pub(crate) struct ProjectRef {
    pub project: Arc<Project>,
    pub revision: u64,
}

impl PartialEq for ProjectRef {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

impl std::ops::Deref for ProjectRef {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.project
    }
}
