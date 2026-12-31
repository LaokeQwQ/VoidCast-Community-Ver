//! Compile-time translations. IDs in catalog/<locale>/studio.json
//! are semantic identifiers, not labels, show data, shortcut keys or commands.
pub type Text = (&'static str, &'static str);

#[inline]
pub const fn get(english: bool, (zh, en): Text) -> &'static str {
    if english {
        en
    } else {
        zh
    }
}

#[inline]
pub fn with<T>(text: Text, select: impl FnOnce(&'static str, &'static str) -> T) -> T {
    select(text.0, text.1)
}

include!(concat!(env!("OUT_DIR"), "/messages.rs"));

#[cfg(test)]
mod catalog_contract {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/catalog/text_build.rs"
    ));
}
