//! Identical error representation for both platform entry points. Keep the
//! choice of language in the UI, not the capture worker or a cached status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Issue(pub(super) &'static str, pub(super) &'static str);

impl Issue {
    pub(super) const fn translated((zh, en): crate::msg::Text) -> Self {
        Self(zh, en)
    }
}
