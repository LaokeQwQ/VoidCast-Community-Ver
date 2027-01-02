//! Offline-first Look library and optional team feed.
mod browse;
mod packs;
mod writes;
use writes::{LookChange, Writes};

use super::*;
use crate::community::discovery::{Card, Lanes, Reference, selected_column};
use crate::community::{CommunityLibrary, LOOK_LAYERS, Look, first_empty_column_in};
use crate::hub_client::{Hub, MAX_FEED_ITEMS};
use crate::workspace::duplicate::column::Column;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Saved,
    Favorites,
    Team,
    Create,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Confirm {
    Delete(usize),
    Publish(usize),
    Replace(Column, usize),
}

enum HubUpdate {
    Refreshed(Vec<Look>),
    Published(Look),
}

impl HubUpdate {
    // A response can arrive after switching back to a local tab. Never
    // reinterpret a local library index as a position in the team feed.
    fn merge(self, feed: &mut Vec<Look>, selection: Option<usize>) -> Option<usize> {
        let previous = selection.and_then(|i| feed.get(i)).cloned();
        match self {
            Self::Refreshed(items) => *feed = items,
            Self::Published(item) => {
                feed.retain(|entry| entry != &item);
                feed.insert(0, item);
                feed.truncate(MAX_FEED_ITEMS);
            }
        }
        selection.map(|_| {
            previous
                .and_then(|look| feed.iter().position(|entry| *entry == look))
                .unwrap_or_default()
        })
    }
}

// An old file picker/read can complete after the user leaves F7 and starts
// a second import. Never commit the first group or clear the new busy state.
#[derive(Default)]
struct LookImport {
    serial: u64,
    pending: Option<u64>,
}

impl LookImport {
    fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn start(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1);
        self.pending = Some(self.serial);
        self.serial
    }

    fn dismiss(&mut self) {
        self.pending = None;
    }

    fn finish(&mut self, ticket: u64) -> bool {
        self.pending.take_if(|t| *t == ticket).is_some()
    }
}

pub(super) struct Exchange {
    pub(super) packs: packs::Desk,
    reference: Option<Reference>,
    team_index: Vec<Card>,
    zoom: Option<(usize, usize)>,
    importing: LookImport,
    writes: Writes,
    library: CommunityLibrary,
    feed: Vec<Look>,
    tab: Tab,
    selected: usize,
    query: Entity<InputState>,
    market_query: Entity<InputState>,
    name: Entity<InputState>,
    author: Entity<InputState>,
    tags: Entity<InputState>,
    pub(super) confirm: Option<Confirm>,
    busy: bool,
    response: Option<String>,
    hub_loaded: bool,
    hub_error: bool,
}

impl Exchange {
    fn hints(english: bool) -> [&'static str; 4] {
        if english {
            [
                "Search by name, #tag or 120–132 BPM",
                "Look name",
                "Creator",
                "Tags, separated by commas",
            ]
        } else {
            [
                "搜索名称、#标签或 120–132 BPM",
                "场景名",
                "作者或别名",
                "标签，用逗号分隔",
            ]
        }
    }

    pub(super) fn localize(&self, english: bool, window: &mut Window, cx: &mut App) {
        self.market_query.update(cx, |input, cx| {
            input.set_placeholder(Self::hints(english)[0], window, cx)
        });
        for (field, hint) in [&self.query, &self.name, &self.author, &self.tags]
            .into_iter()
            .zip(Self::hints(english))
        {
            field.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
    }

    pub(super) fn new(
        english: bool,
        window: &mut Window,
        cx: &mut Context<VoidCastStudioView>,
    ) -> Self {
        let mut field = |placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .validate(|s, _| s.len() <= 1024)
                    .clean_on_escape()
            })
        };
        let [hint, title, who, categories] = Self::hints(english);
        let query = field(hint);
        let market_query = field(hint);
        let name = field(title);
        let author = field(who);
        let tags = field(categories);
        // Filtering plugins must never change the selected Look, the team
        // feed or the search we return to after closing the plugin desk.
        cx.subscribe(
            &market_query,
            |view, field, event: &gpui_component::input::InputEvent, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    view.exchange.packs.filter_market(&field.read(cx).value());
                    cx.notify();
                }
            },
        )
        .detach();
        for (field, search) in [
            (&query, true),
            (&name, false),
            (&author, false),
            (&tags, false),
        ] {
            cx.subscribe(
                field,
                move |view, _, event: &gpui_component::input::InputEvent, cx| {
                    if matches!(event, gpui_component::input::InputEvent::Change) {
                        view.exchange.writes.detach();
                        if search {
                            view.exchange.confirm = None;
                            view.exchange.zoom = None;
                        }
                        cx.notify();
                    }
                },
            )
            .detach();
        }
        Self {
            packs: Default::default(),
            reference: None,
            team_index: Vec::new(),
            zoom: None,
            importing: LookImport::default(),
            writes: Writes::default(),
            library: CommunityLibrary::open(studio_dir()),
            feed: Vec::new(),
            tab: Tab::All,
            selected: 0,
            query,
            market_query,
            name,
            author,
            tags,
            confirm: None,
            busy: false,
            response: None,
            hub_loaded: false,
            hub_error: false,
        }
    }


    fn entry(&self, index: usize) -> Option<&Look> {
        if self.tab == Tab::Team {
            self.feed.get(index)
        } else {
            self.library.entries().get(index)
        }
    }
}

impl VoidCastStudioView {

    fn show_local(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.exchange.tab = if self.exchange.library.is_builtin(index) {
            Tab::All
        } else {
            Tab::Saved
        };
        self.exchange.reference = None;
        self.exchange.zoom = None;
        self.exchange.selected = index;
        self.exchange.confirm = None;
        self.exchange
            .query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.focus_handle.focus(window);
        cx.notify();
    }

    pub(super) fn dismiss_import_look(&mut self) {
        self.exchange.importing.dismiss();
        self.exchange.writes.detach();
    }

    fn import_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.exchange_active() || self.exchange.files_busy() || self.exchange.packs.open {
            return;
        }
        const MAX_PICKED: usize = 32;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            directories: false,
            files: true,
            multiple: true,
            prompt: Some(
                self.tr(crate::msg::exchange::IMPORT_LOOK_JSON_UP_32)
                    .into(),
            ),
        });
        self.exchange.confirm = None;
        let ticket = self.exchange.importing.start();
        let project = self.workspace.arena.project_generation;
        let english = self.prefs.english;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = match choice.await {
                Ok(Ok(Some(paths))) if paths.len() > MAX_PICKED => Some(Err(crate::msg::get(english, crate::msg::exchange::CHOOSE_UP_32_FILES)
                .to_string())),
                Ok(Ok(Some(paths))) if !paths.is_empty() => Some(
                    cx.background_executor()
                        .spawn(async move {
                            paths
                                .into_iter()
                                .enumerate()
                                .map(|(i, path)| {
                                    CommunityLibrary::read_look(&path).map_err(|e| {
                                        crate::msg::exchange::FILE_NOTHING_IMPORTED!(english, i + 1, e = e)
                                    })
                                })
                                .collect::<Result<Vec<_>, String>>()
                        })
                        .await,
                ),
                Ok(Err(_)) | Err(_) => Some(Err(crate::msg::get(english, crate::msg::shared::COULD_NOT_OPEN_FILE_PICKER)
                .to_owned())),
                _ => None,
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.exchange.importing.finish(ticket) {
                    return;
                }
                cx.notify();
                if !this.exchange_active()
                    || this.exchange.packs.open
                    || this.workspace.arena.project_generation != project
                {
                    return;
                }
                let Some(result) = result else {
                    return;
                };
                match result {
                    Ok(items) => this.commit_look(LookChange::Import(items), false, window, cx),
                    Err(e) => this.look_issue(e, cx),
                }
            });
        })
        .detach();
    }

    fn look_issue(&mut self, message: String, cx: &mut Context<Self>) {
        if !self.exchange.writing() {
            self.exchange.writes = Writes::Receipt {
                message: message.clone(),
                failed: true,
            };
        }
        self.flash(message);
        cx.notify();
    }

    fn export_look(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.exchange_active()
            || self.exchange.files_busy()
            || self.exchange.packs.open
            || matches!(self.exchange.tab, Tab::Team | Tab::Create)
        {
            return;
        }
        let Some(expected) = self.exchange.entry(index).cloned() else {
            return;
        };
        let choice = cx.prompt_for_new_path(&self.export_folder(), Some("My-Look.voidlook.json"));
        let ticket = self.exchange.importing.start();
        let project = self.workspace.arena.project_generation;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let path = choice.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.exchange.importing.finish(ticket) {
                    return;
                }
                cx.notify();
                if !this.exchange_active()
                    || this.exchange.packs.open
                    || this.workspace.arena.project_generation != project
                    || matches!(this.exchange.tab, Tab::Team | Tab::Create)
                    || this.exchange.entry(index) != Some(&expected)
                {
                    return;
                }
                match path {
                    Ok(Ok(Some(path))) => {
                        this.commit_look(LookChange::Export(index, path), false, window, cx)
                    }
                    Ok(Ok(None)) => (),
                    _ => this.look_issue(
                        this.tr(crate::msg::exchange::COULD_NOT_OPEN_SAVE_DIALOG)
                            .into(),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn request_hub(&mut self, publish: Option<Look>, cx: &mut Context<Self>) {
        if self.exchange.busy {
            return;
        }
        let Ok(hub) = Hub::configured() else {
            self.flash(crate::hub_client::Problem::Address.message(self.prefs.english));
            return;
        };
        let hub = hub.via(self.prefs.network.download);
        self.exchange.busy = true;
        self.exchange.confirm = None;
        self.exchange.response = None;
        self.exchange.hub_error = false;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(item) = publish {
                        hub.publish(&item).map(|_| HubUpdate::Published(item))
                    } else {
                        hub.recent().map(HubUpdate::Refreshed)
                    }
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.exchange.busy = false;
                this.exchange.hub_error = result.is_err();
                let message = match result {
                    Ok(update) => {
                        let refreshed = matches!(&update, HubUpdate::Refreshed(_));
                        let x = &mut this.exchange;
                        let team_selection = (x.tab == Tab::Team).then_some(x.selected);
                        if let Some(index) = update.merge(&mut x.feed, team_selection) {
                            x.selected = index;
                            x.confirm = None;
                        }
                        x.index_team();
                        if team_selection.is_some() {
                            x.zoom = None;
                        }
                        x.hub_loaded |= refreshed;
                        if refreshed {
                            format!(
                                "{} · {}",
                                this.tr(crate::msg::exchange::UPDATED),
                                this.exchange.feed.len()
                            )
                        } else {
                            this.tr(crate::msg::exchange::PUBLISHED_TEAM_HUB_2)
                                .to_owned()
                        }
                    }
                    Err(err) => err.message(this.prefs.english).to_owned(),
                };
                this.exchange.response = Some(message.clone());
                this.flash(message);
                cx.notify();
            });
        })
        .detach();
    }

    fn source_column(&self) -> u16 {
        let first = self.workspace.deck_start();
        selected_column(&self.workspace)
            .or(self.workspace.arena.active_column)
            .filter(|c| (first..first + DECK_COLUMNS).contains(c))
            .unwrap_or(first)
    }

    fn stage_look(
        &mut self,
        item: &Look,
        dest: u16,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exchange.confirm = None;
        if !self.can_stage_look() || !self.show_action_allowed(false, cx) {
            return;
        }
        let Some(layers) = Lanes::read(&self.workspace).fit(item) else {
            return;
        };
        let mut fitted = item.clone();
        fitted.layers = layers;
        match fitted.stage(&mut self.workspace, dest, replace) {
            Ok(()) => {
                for layer in LOOK_LAYERS {
                    self.gpu.clear_slot_media(layer, dest);
                }
                self.show_drawer(None, window, cx);
                if self.pad_preview_only() && !self.focused_editor() {
                    self.inspect_column(dest);
                }
                self.flash(format!(
                    "{} · {} / {} {} · {}",
                    item.name,
                    self.deck_page_label(usize::from(dest / DECK_COLUMNS)),
                    self.tr(crate::msg::shared::COLUMN),
                    dest % DECK_COLUMNS + 1,
                    if self.board_column() == Some(dest) {
                        self.tr(crate::msg::exchange::REVIEW_FOUR_LAYERS_BELOW)
                    } else if self.pad_preview_only() {
                        self.tr(crate::msg::exchange::TAP_HEADER_REVIEW_ALL_LAYERS)
                    } else {
                        self.tr(crate::msg::exchange::CLICK_HEADER_LAUNCH_RIGHT_CLICK_REVIEW)
                    }
                ));
            }
            Err(e) => self.flash(e),
        }
        cx.notify();
    }

    fn save_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exchange.files_busy() {
            return;
        }

        let x = &self.exchange;
        let tags = x
            .tags
            .read(cx)
            .value()
            .split([',', '，'])
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        let item = Look::from_column(
            &self.workspace,
            self.source_column(),
            &x.name.read(cx).value(),
            &x.author.read(cx).value(),
            tags,
        );
        match item {
            Ok(look) => self.commit_look(LookChange::Save(look), false, window, cx),
            Err(err) => self.look_issue(err, cx),
        }
    }

    fn render_create_look(&self, cx: &mut Context<Self>) -> Div {
        let x = &self.exchange;
        let col = self.source_column();
        let shared = Look::from_column(&self.workspace, col, "_", "_", vec![]).ok();
        let portable = shared
            .as_ref()
            .map_or(0, |item| item.layers.iter().flatten().count());
        let mut form = v_flex().w(px(570.)).gap(px(14.)).mt(px(10.))
            .child(self.heading(format!("{} · {} {} / {} {}", self.tr(crate::msg::exchange::CAPTURE_SELECTED_COLUMN),
                self.tr(crate::msg::shared::DECK), col / DECK_COLUMNS + 1,
                self.tr(crate::msg::shared::COLUMN), col % DECK_COLUMNS + 1)))
            .child(self.body_text(self.tr(crate::msg::exchange::ONLY_BUILT_GENERATORS_BPM_TAGS_ARE)));
        if let Some(look) = shared {
            form = form.child(self.look_strip(&look, 105.));
        }
        if portable == 0 {
            form = form.child(self.body_text(self.tr(crate::msg::exchange::SELECT_COLUMN_THAT_CONTAINS_BUILT_GENERATOR)));
        }
        form.child(self.body_text(format!(
            "{portable} / 4   ·   {:.1} BPM",
            self.workspace.arena.bpm
        )))
        .child(Input::new(&x.name).w_full())
        .child(Input::new(&x.author).w_full())
        .child(Input::new(&x.tags).w_full())
        .child(
            self.keycap(
                "look-save",
                self.tr(crate::msg::exchange::SAVE_MY_LIBRARY),
                true,
            )
            .when(portable == 0, |s| s.opacity(0.5).cursor_default())
            .when(portable > 0, |s| {
                let project = self.workspace.arena.project_generation;
                s.on_click(cx.listener(move |this, _, window, cx| {
                    if this.drawer == Some(Drawer::Community)
                        && this.exchange.tab == Tab::Create
                        && !this.exchange.packs.open
                        && !this.show_guard.reviewing()
                        && this.workspace.arena.project_generation == project
                        && this.source_column() == col
                    {
                        this.save_column(window, cx);
                    }
                }))
            }),
        )
    }

    /// The picker strips can be just 21 px across. Use a dot cluster while
    /// the GPU warms a thumbnail and one quiet dash for an unoccupied layer.
    /// Labels belong below the large previews, never inside these slivers.
    fn look_frame(&self, shader: Option<u8>, fit: ObjectFit) -> Div {
        let p = self.theme.palette;
        let frame = div()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(to_gpui_rgb(p.arena_well()));
        let Some(id) = shader else {
            return frame.child(
                div()
                    .w(px(9.))
                    .h(px(2.))
                    .rounded(px(1.))
                    .bg(to_gpui_hsla_alpha(p.arena_muted(), 0.4)),
            );
        };
        if let Some(image) = self.gpu.starter_thumb(id) {
            return if matches!(fit, ObjectFit::Contain) {
                frame.child(self.gpu.monitors.image(image, false))
            } else {
                frame.child(img(ImageSource::Render(image)).size_full().object_fit(fit))
            };
        }
        let dots = [0.42, 0.85, 0.42].map(|opacity| {
            div()
                .size(px(3.))
                .rounded(px(2.))
                .bg(to_gpui_hsla_alpha(p.arena_teal_bright(), opacity))
        });
        frame
            .bg(to_gpui_rgb(p.arena_header()))
            .gap(px(2.))
            .children(dots)
    }

    fn look_strip(&self, look: &Look, height: f32) -> Div {
        let mut row = h_flex().w_full().gap(px(4.));
        for (i, shader) in look.layers.into_iter().enumerate() {
            let caption = shader.map_or("—", |id| shader_title(id, self.desk_copy()));
            row = row.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        self.look_frame(shader, ObjectFit::Cover)
                            .h(px(height))
                            .w_full()
                            .rounded(px(5.)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(4.))
                            .child(self.body_text(format!("L{}", i + 1)).flex_shrink_0())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(crate::theme::compact_px(12.))
                                    .child(caption),
                            ),
                    ),
            );
        }
        row
    }

    fn look_mosaic(&self, look: &Look, width: f32, height: f32) -> Div {
        h_flex()
            .w(px(width))
            .h(px(height))
            .gap(px(2.))
            .flex_shrink_0()
            .rounded(px(6.))
            .overflow_hidden()
            .children(look.layers.map(|id| {
                self.look_frame(id, ObjectFit::Cover)
                    .flex_1()
                    .h_full()
                    .min_w_0()
            }))
    }

    fn render_hub_status(&self, origin: &str) -> Div {
        let x = &self.exchange;
        let p = self.theme.palette;
        let (title, detail, accent) = if x.busy {
            (
                self.tr(crate::msg::exchange::CONNECTING_TEAM_HUB),
                self.tr(crate::msg::exchange::FETCHING_SHARED_LOOKS_LOCAL_LIBRARY_REMAINS),
                p.arena_teal_bright(),
            )
        } else if x.hub_error {
            (
                self.tr(crate::msg::exchange::TEAM_REQUEST_NOT_COMPLETED),
                x.response.as_deref().unwrap_or(self.tr(crate::msg::exchange::REQUEST_FAILED_RETRY_WHEN_READY)),
                p.arena_red(),
            )
        } else if !x.hub_loaded && !x.feed.is_empty() {
            (
                self.tr(crate::msg::exchange::PUBLISHED_TEAM_HUB),
                self.tr(crate::msg::exchange::REFRESH_LOAD_FULL_TEAM_LIST),
                p.arena_teal_bright(),
            )
        } else if x.hub_loaded && x.feed.is_empty() {
            (
                self.tr(crate::msg::exchange::TEAM_LIBRARY_EMPTY),
                self.tr(crate::msg::exchange::NO_SHARED_LOOKS_YET_SAVE_ONE),
                p.arena_teal_bright(),
            )
        } else if x.hub_loaded {
            (
                self.tr(crate::msg::exchange::TEAM_LOOKS),
                x.response.as_deref().unwrap_or(self.tr(crate::msg::exchange::LIST_REFLECTS_LATEST_MANUAL_REFRESH)),
                p.arena_teal_bright(),
            )
        } else if origin.starts_with("请检查") || origin.starts_with("Check ") {
            (
                self.tr(crate::msg::exchange::HUB_NOT_CONFIGURED),
                self.tr(crate::msg::exchange::SET_VOIDCAST_HUB_URL_CONNECT_LOCAL),
                p.arena_red(),
            )
        } else {
            (self.tr(crate::msg::exchange::HUB_ADDRESS_CONFIGURED),
                self.tr(crate::msg::exchange::CONNECTION_HAS_NOT_BEEN_CHECKED_YET),
                p.arena_teal_bright())
        };
        let pulse = if x.busy {
            36. + ((self.elapsed_sec * 1.7).sin().abs() * 96.)
        } else {
            156.
        };
        let mut card = v_flex()
            .w_full()
            .gap(px(7.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .bg(to_gpui_rgb(p.arena_well()))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(7.))
                            .h(px(7.))
                            .rounded(px(4.))
                            .bg(to_gpui_rgb(accent)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(crate::theme::ui_px(13.))
                            .child(title),
                    )
                    .child(div().flex_1())
                    .child(self.body_text(format!("Hub  ·  {origin}")).truncate()),
            );
        if x.busy {
            card = card.child(
                div()
                    .h(px(3.))
                    .w_full()
                    .rounded(px(2.))
                    .bg(to_gpui_rgb(p.arena_seam()))
                    .child(
                        div()
                            .h(px(3.))
                            .w(px(pulse))
                            .rounded(px(2.))
                            .bg(to_gpui_rgb(accent)),
                    ),
            );
        }
        card.child(
            self.body_text(detail.to_owned())
                .text_color(to_gpui_rgb(if x.hub_error {
                    p.arena_text()
                } else {
                    p.arena_muted()
                })),
        )
    }

    pub(super) fn render_exchange(&self, cx: &mut Context<Self>) -> Div {
        if self.exchange.packs.open {
            return self.render_packs(cx);
        }
        self.render_look_browser(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(index: usize) -> Look {
        Look {
            version: 1,
            name: format!("Look {index}"),
            author: "Studio".into(),
            tags: vec![],
            bpm: 123.,
            layers: [Some(2), None, None, None],
        }
    }

    #[test]
    fn team_results_do_not_reset_local_selection_or_replace_a_different_look() {
        let mut feed = vec![look(0), look(1)];
        let refreshed = HubUpdate::Refreshed(vec![look(2), look(0), look(1)]);
        assert_eq!(refreshed.merge(&mut feed, Some(1)), Some(2));
        assert_eq!(HubUpdate::Refreshed(vec![]).merge(&mut feed, None), None);
        assert_eq!(HubUpdate::Published(look(3)).merge(&mut feed, None), None);
        assert_eq!(feed, vec![look(3)]);
        let col = StudioWorkspace::new().column_at(1).unwrap();
        assert!(Confirm::Replace(col, 0) != Confirm::Replace(col, 1));
    }

    #[test]
    fn closing_and_reopening_the_library_retires_old_json_imports() {
        let mut import = LookImport::default();
        let first = import.start();
        assert!(import.busy());
        import.dismiss();
        assert!(!import.busy());
        assert!(!import.finish(first));
        let second = import.start();
        assert!(!import.finish(first));
        assert!(import.busy());
        assert!(import.finish(second));
        assert!(!import.busy());
        assert!(!import.finish(second));
    }

    #[test]
    fn publishing_moves_existing_item_to_front_and_bounds_the_feed() {
        let mut feed = (0..MAX_FEED_ITEMS).map(look).collect::<Vec<_>>();
        assert_eq!(
            HubUpdate::Published(look(3)).merge(&mut feed, Some(3)),
            Some(0)
        );
        assert_eq!(feed.iter().filter(|item| **item == look(3)).count(), 1);
        assert_eq!(
            HubUpdate::Published(look(99)).merge(&mut feed, Some(0)),
            Some(1)
        );
        assert_eq!(feed.len(), MAX_FEED_ITEMS);
        assert_eq!(feed[0], look(99));
        assert!(!feed.contains(&look(MAX_FEED_ITEMS - 1)));
    }
}
