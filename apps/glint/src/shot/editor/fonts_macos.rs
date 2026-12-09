use std::sync::{Arc, OnceLock};

pub(super) use super::text::search_fonts as search;

static FAMILIES: OnceLock<Arc<Vec<Arc<str>>>> = OnceLock::new();

pub(super) fn start() {
    names();
}

pub(super) fn names() -> Option<Arc<Vec<Arc<str>>>> {
    Some(FAMILIES.get_or_init(|| {
        let mut fonts = glint_shell::macos::graphics::font_families();
        fonts.sort_by_cached_key(|name| (name != super::text::UI_FONT, name.to_lowercase()));
        fonts.dedup();
        Arc::new(fonts.into_iter().map(Arc::from).collect())
    }).clone())
}

pub(super) fn ready(index: usize) -> Option<bool> {
    (index < names()?.len()).then_some(false)
}
