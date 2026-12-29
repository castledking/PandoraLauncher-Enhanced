use gpui::{AnyElement, App, Context, Render, Window};

pub trait Page: Sized + Render {
    /// What there is to do on the page as a whole, shown above it.
    fn controls(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    fn scrollable(&self, cx: &App) -> bool;

    /// Whether to draw the page toolbar on glass.
    fn on_glass(&self, _: &App) -> bool {
        false
    }
}
