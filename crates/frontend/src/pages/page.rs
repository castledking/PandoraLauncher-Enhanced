use gpui::{AnyElement, App, Context, Render, Window};

pub trait Page: Sized + Render {
    /// What there is to do on the page as a whole, shown above it.
    fn controls(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    fn scrollable(&self, cx: &App) -> bool;

    /// Whether the page is a pane of glass up to its edges, so that what's above it is as well.
    fn on_glass(&self, _: &App) -> bool {
        false
    }
}
