//! Offline, explicitly bundled Look samples. The index supplies copy, not
//! filenames, URLs or executable content. More entries may exist upstream.
use super::*;
use crate::{community::discovery::Query, voidpkg};
use serde::Deserialize;

// The guide links to installable packs and their checksums. The source
// marketplace directory itself contains only index and manifest files.
fn marketplace_guide(english: bool) -> &'static str {
    if english {
        "https://github.com/LaokeQwQ/VoidCast-Community-Ver/blob/main/docs/PLUGINS.md"
    } else {
        "https://github.com/LaokeQwQ/VoidCast-Community-Ver/blob/main/docs/PLUGINS.zh-CN.md"
    }
}

macro_rules! source {
    ($($part:literal),+) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../marketplace/", $($part),+))
    };
}

type SourcePair = (&'static str, &'static [u8], &'static [u8]);
macro_rules! bundle {
    ($id:literal) => {
        (
            $id,
            source!($id, "/manifest.json"),
            source!($id, "/payload.json"),
        )
    };
}

const INDEX: &[u8] = source!("index.json");
const BUNDLED: [SourcePair; 3] = [
    bundle!("community.blue-hour"),
    bundle!("community.mercury-fold"),
    bundle!("community.vanishing-point"),
];

#[derive(Deserialize)]
struct Index {
    schema_version: String,
    items: Vec<Summary>,
}

#[derive(Deserialize)]
struct Summary {
    id: String,
    name: String,
    version: String,
    author: String,
    license: String,
    sha256: String,
    kind: String,
    profile: String,
    min_studio: String,
    preview: Preview,
}

#[derive(Deserialize)]
struct Preview {
    #[serde(rename = "zh-CN")]
    zh: String,
    en: String,
}

struct Listing {
    inspection: Arc<Inspection>,
    search: Card,
    preview: Preview,
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut parts = text.split('.');
    let result = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(result)
}

impl Listing {
    fn checked(item: Summary, manifest: &[u8], payload: &[u8]) -> Option<Self> {
        let pack = voidpkg::decode_parts(manifest, payload).ok()?;
        if pack.kind != voidpkg::Kind::ShowTemplate
            || item.kind != "show-template"
            || item.profile != "look-v1"
            || version(&item.min_studio)? > version(env!("CARGO_PKG_VERSION"))?
            || item.id != pack.id
            || item.name != pack.name
            || item.version != pack.version
            || item.author != pack.author
            || item.license.is_empty()
            || item.license != pack.license
            || item.sha256 != pack.sha256
            || [&item.preview.en, &item.preview.zh].iter().any(|text| {
                text.trim().is_empty()
                    || text.chars().count() > 200
                    || text.chars().any(char::is_control)
            })
        {
            return None;
        }
        let inspection = Inspection::from_package(pack, true).ok()?;
        let Item::Scene(look) = &inspection.item else {
            return None;
        };
        if look.name != item.name || look.author != item.author {
            return None;
        }
        Some(Self {
            search: Card::new(look),
            inspection: Arc::new(inspection),
            preview: item.preview,
        })
    }
}

fn catalog(bytes: &[u8]) -> Option<Vec<Listing>> {
    let mut index: Index = serde_json::from_slice(bytes).ok()?;
    if index.schema_version != "1" {
        return None;
    }
    BUNDLED
        .into_iter()
        .map(|(id, manifest, payload)| {
            let at = index.items.iter().position(|row| row.id == id)?;
            let item = index.items.swap_remove(at);
            if index.items.iter().any(|row| row.id == id) {
                return None;
            }
            Listing::checked(item, manifest, payload)
        })
        .collect()
}

pub(super) struct Page {
    listings: Vec<Listing>,
    visible: Vec<usize>,
    selected: Option<usize>,
}

impl Page {
    pub(super) fn new(query: &str) -> Self {
        let mut page = Self {
            listings: catalog(INDEX).unwrap_or_default(),
            visible: Vec::new(),
            selected: None,
        };
        page.filter(query);
        page
    }

    pub(super) fn filter(&mut self, text: &str) {
        let query = Query::parse(text);
        self.visible.clear();
        for (i, listing) in self.listings.iter().enumerate() {
            if let Item::Scene(look) = &listing.inspection.item {
                if query.matches(&listing.search, look) {
                    self.visible.push(i);
                }
            }
        }
        self.selected = self
            .selected
            .filter(|i| self.visible.contains(i))
            .or_else(|| self.visible.first().copied());
    }

    pub(super) fn selected_card(&self) -> Option<&Arc<Inspection>> {
        Some(&self.listings.get(self.selected?)?.inspection)
    }

    pub(super) fn suspend(&mut self) {
        self.selected = None;
    }

    pub(super) fn description(&self, en: bool) -> Option<String> {
        let text = &self.listings.get(self.selected?)?.preview;
        Some(if en { text.en.clone() } else { text.zh.clone() })
    }

    pub(super) fn empty_message(&self, en: bool) -> &'static str {
        if !self.visible.is_empty() {
            return crate::msg::get(en, crate::msg::exchange::CHOOSE_LOOK_PREVIEW);
        }
        match (self.listings.is_empty(), en) {
            (true, true) => "Bundled samples failed validation. You can still open a local file.",
            (true, false) => "内置场景校验未通过，仍可打开本机文件。",
            (false, true) => "No matching Looks. Try a tag or clear the search.",
            (false, false) => "没有匹配的场景。换个标签，或清空搜索。",
        }
    }
}

impl Desk {
    fn choose_market(&mut self, rev: u64, index: usize) -> bool {
        if !self.current(rev) {
            return false;
        }
        let Some(page) = &mut self.market else {
            return false;
        };
        if !page.visible.contains(&index) {
            return false;
        }
        page.selected = Some(index);
        self.revision = self.revision.wrapping_add(1);
        self.status = None;
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn market_shelf(&self, page: &Page, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let rev = self.exchange.packs.revision;
        let en = self.prefs.english;
        let mut shelf = v_flex()
            .w(px(286.))
            .flex_shrink_0()
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(9.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .child(self.heading(self.tr(crate::msg::exchange::BUNDLED_LOOKS)))
                    .child(div().flex_1())
                    .child(self.body_text(format!("{} / {}", page.visible.len(), BUNDLED.len()))),
            )
            .child(
                Input::new(&self.exchange.market_query)
                    .small()
                    .cleanable(true)
                    .w_full(),
            );
        for &i in &page.visible {
            let item = &page.listings[i].inspection;
            let Item::Scene(look) = &item.item else {
                continue;
            };
            let selected = page.selected == Some(i);
            let saved = self.exchange.library.entries().contains(look);
            let tag = look.tags.iter().find(|t| t.is_ascii() == en);
            let mut meta = format!("{:.0} BPM", look.bpm);
            if let Some(tag) = tag {
                meta.push_str(" · ");
                meta.push_str(tag);
            }
            let tile = h_flex()
                .id(("market-item", i))
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(9.))
                .p(px(7.))
                .rounded(px(7.))
                .border_1()
                .border_color(to_gpui_rgb(if selected {
                    p.arena_teal()
                } else {
                    p.arena_seam()
                }))
                .bg(to_gpui_rgb(if selected {
                    p.arena_control()
                } else {
                    p.arena_well()
                }))
                .cursor_pointer()
                .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
                .child(
                    self.look_frame(
                        look.layers.iter().flatten().copied().next(),
                        ObjectFit::Cover,
                    )
                    .w(px(58.))
                    .h(px(42.))
                    .flex_shrink_0()
                    .rounded(px(5.)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(self.heading(look.name.clone()).truncate())
                        .child(self.body_text(meta).truncate()),
                )
                .when(saved, |tile| {
                    tile.child(
                        self.body_text("✓")
                            .text_color(to_gpui_rgb(p.arena_teal_bright())),
                    )
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    if view.packs_ready() && view.exchange.packs.choose_market(rev, i) {
                        view.focus_handle.focus(window);
                        cx.notify();
                    }
                }));
            shelf = shelf.child(tile);
        }
        shelf.child(
            self.keycap(
                "market-github",
                self.tr(crate::msg::exchange::MORE_GITHUB),
                false,
            )
            .on_click(cx.listener(move |view, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 1
                    && view.packs_ready()
                    && view.exchange.packs.current(rev)
                    && view.exchange.packs.market.is_some()
                {
                    cx.open_url(marketplace_guide(view.prefs.english));
                }
            })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marketplace_points_to_a_localized_install_guide() {
        for (en, leaf) in [(true, "PLUGINS.md"), (false, "PLUGINS.zh-CN.md")] {
            let url = marketplace_guide(en);
            assert!(url.starts_with("https://github.com/LaokeQwQ/VoidCast-Community-Ver/"));
            assert!(url.ends_with(&format!("/docs/{leaf}")));
        }
    }

    #[test]
    fn marketplace_samples_match_their_index_and_import_as_read_only_looks() {
        let listings = catalog(INDEX).expect("bundled marketplace index");
        assert_eq!(listings.len(), BUNDLED.len());
        for (listing, (id, _, _)) in listings.iter().zip(BUNDLED) {
            let Some(content::Origin::Package(source)) = &listing.inspection.source else {
                panic!("built-in examples must retain their original attribution")
            };
            assert_eq!(source.id, id);
            assert!(!source.license.is_empty());
            assert!(matches!(listing.inspection.item, Item::Scene(_)));
            assert_ne!(listing.preview.en, listing.preview.zh);
        }
    }

    #[test]
    fn marketplace_rejects_replaced_bytes_or_catalog_drift() {
        let (_, manifest, payload) = BUNDLED[0];
        let mut changed = payload.to_vec();
        changed.push(b' ');
        assert_eq!(
            voidpkg::decode_parts(manifest, &changed),
            Err(voidpkg::Error::Checksum)
        );
        let mut index: serde_json::Value = serde_json::from_slice(INDEX).unwrap();
        let items = index["items"].as_array_mut().unwrap();
        let at = items
            .iter()
            .position(|row| row["id"] == BUNDLED[0].0)
            .unwrap();
        items.push(items[at].clone());
        assert!(catalog(&serde_json::to_vec(&index).unwrap()).is_none());
        index["items"].as_array_mut().unwrap().pop();
        index["items"][at]["sha256"] = serde_json::json!("0".repeat(64));
        assert!(catalog(&serde_json::to_vec(&index).unwrap()).is_none());
    }

    #[test]
    fn marketplace_filtering_never_retargets_an_old_click_or_exposes_the_local_card() {
        let original = Page::new("").selected_card().unwrap().clone();
        let mut desk = Desk {
            open: true,
            active: Some(original.clone()),
            mix: 35,
            ..Default::default()
        };
        desk.switch_market(true, "#流体 100–115 BPM");
        assert_eq!(desk.selected_card().unwrap().name, "Mercury Fold");
        let mercury = desk.revision;
        desk.filter_market("122 #GEOMETRY");
        assert_eq!(desk.selected_card().unwrap().name, "Vanishing Point");
        assert!(!desk.choose_market(mercury, 2));
        assert!(!desk.choose_market(desk.revision, 1));
        desk.filter_market("no-matches");
        assert!(desk.selected_card().is_none());
        desk.filter_market("");
        assert!(desk.choose_market(desk.revision, 1));
        assert_eq!(desk.selected_card().unwrap().name, "Mercury Fold");
        let rev = desk.request();
        desk.switch_market(false, "");
        assert!(desk.market.is_some());
        assert!(desk.complete(rev));
        desk.failed_open("bad file");
        assert!(desk.selected_card().is_none());
        assert!(desk.market.is_some());
        desk.switch_market(false, "");
        assert!(Arc::ptr_eq(desk.selected_card().unwrap(), &original));
        assert_eq!(desk.mix, 35);
    }
}
