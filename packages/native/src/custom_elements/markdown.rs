//! `<markdown>` — GitHub-flavoured markdown rendered natively and selectable.
//!
//! ```tsx
//! <markdown source={text} theme={{ accent: '#7c86ff' }} onLinkClick={(e) => {}} />
//! ```
//!
//! Every paragraph, heading, table cell and code line registers into the shared
//! selection registry in document order, so a drag can start in a heading and
//! end inside a fenced code block, and Cmd+C copies the whole span.

use std::rc::Rc;
use std::sync::Arc;

use gpui::SharedString;

use super::{CustomElement, CustomElementFactory, CustomRenderContext};
use crate::markdown::parser::{parse, BlockTree};
use crate::markdown::render::{render_tree, MdContext};
use crate::renderer::emit_event_full;
use crate::theme::Theme;

pub struct MarkdownFactory;

impl CustomElementFactory for MarkdownFactory {
    fn element_type(&self) -> &str {
        "markdown"
    }

    fn create(&self, _id: u64) -> Box<dyn CustomElement> {
        Box::new(MarkdownElement::default())
    }
}

#[derive(Default)]
pub struct MarkdownElement {
    source: String,
    theme: Theme,
    theme_layout_json: Option<serde_json::Value>,
    stream: Option<crate::markdown_style::StreamStyle>,
    next_blink: Option<std::time::Instant>,
    /// Parsed tree for the current source. `Rc` so a frame clones a pointer
    /// rather than every block, string and inline run in the document.
    tree: Option<Rc<BlockTree>>,
    parsed_len: Option<usize>,
    parsed_hash: Option<u64>,
    document: Option<String>,
    revision: u32,
    start_block: usize,
    end_block: Option<usize>,
    document_lease: Option<Arc<crate::markdown_document::Document>>,
    viewport: crate::markdown_view::Cache,
}

fn strip_stream_from_theme(value: &serde_json::Value) -> serde_json::Value {
    let mut cloned = value.clone();
    if let Some(md) = cloned.get_mut("markdown").and_then(|v| v.as_object_mut()) {
        md.remove("stream");
    }
    cloned
}

impl MarkdownElement {
    fn tree(&mut self) -> Rc<BlockTree> {
        let hash = hash64(&self.source);
        let stale = self.parsed_hash != Some(hash) || self.parsed_len != Some(self.source.len());
        if stale || self.tree.is_none() {
            self.tree = Some(Rc::new(parse(&self.source)));
            self.parsed_hash = Some(hash);
            self.parsed_len = Some(self.source.len());
        }
        self.tree.clone().expect("just parsed")
    }
}

fn hash64(source: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
}

impl CustomElement for MarkdownElement {
    fn render(
        &mut self,
        ctx: CustomRenderContext,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<crate::renderer::GpuixView>,
    ) -> gpui::AnyElement {
        use gpui::prelude::*;
        crate::koko_icon::set_renderer(cx.svg_renderer());

        let theme = self.theme.clone();
        if let Some(id) = &self.document {
            let lease_rev = self.document_lease.as_ref().map(|d| d.revision);
            if lease_rev != Some(self.revision) {
                if let Some(doc) = crate::markdown_document::lookup_or_latest(id, self.revision) {
                    if lease_rev != Some(doc.revision) {
                        self.document_lease = Some(doc.clone());
                        crate::markdown::render::invalidate_document(&self.viewport, &doc, self.start_block, self.end_block);
                    }
                } else if self.document_lease.is_none() {
                    self.viewport.borrow_mut().clear();
                }
            }
        } else {
            self.document_lease = None;
        }
        let document = self.document_lease.clone();
        let tree = if document.is_none() { Some(self.tree()) } else { None };
        let active_stream = self.stream.clone().or_else(|| theme.markdown.stream.clone());
        let should_blink = active_stream.as_ref().is_some_and(|s| s.caret && s.caret_blink && s.caret_visible)
            && window.is_window_active();
        if should_blink {
            let now = std::time::Instant::now();
            if self.next_blink.is_none_or(|t| now >= t) {
                let ms = 500 - (crate::markdown::render::epoch_ms_u64() % 500);
                let wait = std::time::Duration::from_millis(ms.max(16));
                self.next_blink = Some(now + wait);
                cx.spawn_in(window, async move |_, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = cx.update(|window, _| window.refresh());
                })
                .detach();
            }
        } else {
            self.next_blink = None;
        }

        // Link clicks are hit-tested per byte range inside the painted text, so
        // clicking prose emits nothing and clicking the second link emits the
        // second URL.
        let on_link: Option<Arc<dyn Fn(&str, Option<(f64, f64)>)>> = if ctx.events.contains("linkClick") || ctx.events.contains("linkContextMenu") {
            let callback = ctx.event_callback.clone();
            let element_id = ctx.id;
            let context_menu = ctx.events.contains("linkContextMenu");
            let link_click = ctx.events.contains("linkClick");
            Some(Arc::new(move |url: &str, at: Option<(f64, f64)>| {
                let url = url.to_string();
                if (at.is_some() && !context_menu) || (at.is_none() && !link_click) { return; }
                emit_event_full(&callback, element_id, if at.is_some() { "linkContextMenu" } else { "linkClick" }, |p| {
                    p.value = Some(url);
                    if let Some((x, y)) = at { p.x = Some(x); p.y = Some(y); p.is_right_click = Some(true); }
                });
            }))
        } else {
            None
        };

        let mut md = MdContext::new(
            ctx.id,
            ctx.selection.clone(),
            ctx.selectable,
            ctx.selection_wash,
            theme.clone(),
            on_link,
            ctx.highlight_set.clone(),
        );
        md.stream = active_stream;
        let body = if let Some(document) = document {
            md.viewport = Some(self.viewport.clone());
            crate::markdown::render::render_document(document, &mut md, window,self.start_block,self.end_block)
        } else { render_tree(tree.as_ref().unwrap(), &mut md, window) };

        let container = gpui::div()
            .id(SharedString::from(format!("__gpuix_markdown_{}", ctx.id)))
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .text_size(gpui::px(theme.metrics.md_text_size))
            .line_height(gpui::px(theme.metrics.md_line_height));

        super::custom_surface(container, &ctx)
            .child(body)
            .into_any_element()
    }

    fn set_prop(&mut self, key: &str, value: serde_json::Value) {
        match key {
            "source" => self.source = value.as_str().unwrap_or("").to_string(),
            "document" => {
                let next = value.as_str().map(str::to_owned);
                if self.document != next {
                    self.document = next;
                    self.document_lease = None;
                    self.viewport.borrow_mut().clear();
                }
            }
            "startBlock" => {
                let next = value.as_u64().unwrap_or(0) as usize;
                if self.start_block != next {
                    self.start_block = next;
                    self.viewport.borrow_mut().clear();
                }
            }
            "endBlock" => {
                let next = value.as_u64().map(|n| n as usize);
                if self.end_block != next {
                    self.end_block = next;
                    self.viewport.borrow_mut().clear();
                }
            }
            "revision" => self.revision = value.as_u64().unwrap_or(0) as u32,
            "stream" => {
                self.stream = if value.is_null() {
                    None
                } else {
                    serde_json::from_value(value).ok()
                };
            }
            "theme" => {
                self.theme = Theme::from_prop(Some(&value));
                let layout = strip_stream_from_theme(&value);
                if self.theme_layout_json.as_ref() != Some(&layout) {
                    self.theme_layout_json = Some(layout);
                    self.viewport.borrow_mut().clear();
                }
            }
            _ => {}
        }
    }

    fn supported_props(&self) -> &'static [&'static str] {
        &["source", "theme", "stream", "document", "revision", "startBlock", "endBlock"]
    }

    fn supported_events(&self) -> &'static [&'static str] {
        &["linkClick", "linkContextMenu", "click", "mouseEnter", "mouseLeave", "fileDrop"]
    }

    fn destroy(&mut self) {
        self.tree = None;
        self.document_lease = None;
        self.next_blink = None;
        self.viewport.borrow_mut().clear();
    }
}
