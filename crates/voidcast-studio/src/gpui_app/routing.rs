//! Network controls keep unsaved edits separate from active listeners.
use super::*;
mod art_discovery;
use crate::network::{self, Inventory, NetworkSettings, Route};
use crate::transfer::{Event, Failure, Transfer, TransferConfig};
use std::net::Ipv4Addr;

// The settings pane and the standalone F8 drawer have different gutters.
// Give only the outer container a fixed width. All cards and rows inside it
// share the same content box, including native inputs and preview controls.
pub(super) const NETWORK_DRAWER_WIDTH: f32 = 790.;
const DRAWER_BORDER: f32 = 1.;
const GUTTER: f32 = 20.;
const CARD_PAD: f32 = 12.;
const NETWORK_CARD_WIDTH: f32 = NETWORK_DRAWER_WIDTH - DRAWER_BORDER - 2. * GUTTER;

pub(super) fn network_row() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap(px(8.))
}

// Unlike a fixed-height text menu item, a custom item can grow to show long
// device names without drawing over the next option or its check mark.
pub(super) fn network_choice(text: String) -> PopupMenuItem {
    let text = SharedString::from(text);
    PopupMenuItem::element(move |_, _| {
        div()
            .min_w_0()
            .max_w(px(458.))
            .overflow_hidden()
            .child(text.clone())
    })
}

fn short_filename(name: &str) -> String {
    match name.char_indices().nth(12) {
        Some((end, _)) => format!("{}…", &name[..end]),
        None => name.to_owned(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct NdiIntent {
    project: u64,
    size: [u32; 2],
    delay: u16,
    ip: Ipv4Addr,
    sessions: on_air::Sessions,
    input: Option<u16>,
    picture: super::output_settings::Picture,
    layers: super::output_settings::OutputLayers,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendGesture {
    Start(NdiIntent, Option<Instant>),
    Stop(u64),
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    All,
    Audio,
    Video,
    Adapters,
    Sharing,
}

impl Section {
    pub(super) fn audio(self) -> bool {
        matches!(self, Self::All | Self::Audio)
    }
    pub(super) fn video(self) -> bool {
        matches!(self, Self::All | Self::Video)
    }
}

pub(super) struct NetworkPanel {
    pub(super) link_arm: super::link::LinkArm,
    pub(super) section: Section,
    pub(super) ndi_input: ndi_input::Panel,
    pub(super) meter: ndi_meter::Meter,
    confirm_send: Option<(NdiIntent, Instant)>,
    pub(super) draft: NetworkSettings,
    pub(super) spout: spout::Panel,
    #[cfg(windows)]
    pub(super) capture: capture_input::Panel,
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) audio: capture_input::audio::Panel,
    inventory: Inventory,
    inspecting: bool,
    inventory_error: Option<String>,
    ndi_busy: bool,
    ndi: Option<String>,
    sender: Option<ndi_output::Sender>,
    service: Option<Transfer>,
    service_status: Option<String>,
    busy: bool,
    progress: Option<(String, u64, u64)>,
    completed: Option<(PathBuf, String, u64)>,
    failure: Option<String>,
}

impl NetworkPanel {
    pub(super) fn new(draft: NetworkSettings) -> Self {
        Self {
            draft,
            link_arm: Default::default(),
            section: Section::All,
            ndi_input: ndi_input::Panel::default(),
            meter: Default::default(),
            confirm_send: None,
            spout: spout::Panel::default(),
            #[cfg(windows)]
            capture: capture_input::Panel::default(),
            #[cfg(any(windows, target_os = "macos"))]
            audio: capture_input::audio::Panel::default(),
            inventory: Inventory::default(),
            inspecting: false,
            inventory_error: None,
            ndi_busy: false,
            ndi: None,
            sender: None,
            service: None,
            service_status: None,
            busy: false,
            progress: None,
            completed: None,
            failure: None,
        }
    }

    fn finish_refresh(&mut self, result: Result<Inventory, String>) {
        self.inspecting = false;
        match result {
            Ok(inventory) => {
                self.inventory = inventory;
                self.inventory_error = None;
            }
            Err(err) => {
                // The previous enumeration is not evidence that this adapter
                // or NDI runtime is still present. Keep active senders intact.
                self.inventory = Inventory::default();
                self.inventory_error = Some(err);
            }
        }
    }

    fn confirming_send(&self, request: NdiIntent) -> bool {
        self.confirm_send.is_some_and(|(expected, since)| {
            expected == request && since.elapsed() < Duration::from_secs(5)
        })
    }

    pub(super) fn ndi_inventory(&self) -> Result<&Inventory, &str> {
        self.inventory_error.as_deref().map_or(Ok(&self.inventory), Err)
    }

    pub(super) fn ndi_scanning(&self) -> bool {
        self.inspecting || self.ndi_busy
    }

    pub(super) fn can_start_ndi(&self, ip: Ipv4Addr) -> bool {
        !self.inspecting
            && self.inventory_error.is_none()
            && self.inventory.ndi_available
            && (ip.is_unspecified() || self.inventory.adapters.iter().any(|a| a.ip == ip))
    }

    pub(super) fn ndi_session(&self) -> Option<u64> {
        self.sender.as_ref().map(|sender| sender.session)
    }

    pub(super) fn ndi_between_heartbeats(&self, now: Instant) -> bool {
        self.sender.as_ref().is_some_and(|sender| sender.between_heartbeats(now))
    }

    pub(super) fn ndi_fps(&self) -> Option<f32> {
        self.sender.as_ref().filter(|s| s.live).and_then(ndi_output::Sender::fps)
    }

    pub(super) fn ndi_live(&self) -> bool {
        self.sender.as_ref().is_some_and(ndi_output::Sender::submitted)
    }

    pub(super) fn ndi_status(&self) -> Option<ndi_output::Status> {
        self.sender.as_ref().filter(|s| s.live).map(ndi_output::Sender::status)
    }

    pub(super) fn cancel_ndi_actions(&mut self) {
        self.meter.cancel();
        self.confirm_send = None;
        self.ndi_input.cancel_take();
    }

    pub(super) fn stop_all_inputs(&mut self, gpu: &mut GpuPreviewPipeline) {
        self.confirm_send = None;
        self.ndi_input.stop(gpu);
        self.ndi_input.forget_sources();
        #[cfg(windows)]
        self.capture.stop(gpu);
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.audio.stop();
            gpu.set_audio_features(None);
        }
        self.spout.stop_input(gpu);
    }

    pub(super) fn emergency_stop_outputs(&mut self) {
        self.meter.cancel();
        if let Some(mut sender) = self.sender.take() {
            sender.emergency_cut();
        }
        self.spout.emergency_stop();
        self.ndi = Some("NDI output emergency cut".into());
    }

    pub(super) fn progress_label(&self) -> Option<String> {
        self.progress.as_ref().map(|(source, done, size)| {
            format!(
                "{}  {}%",
                source.to_uppercase(),
                done.saturating_mul(100) / size.max(&1)
            )
        })
    }

    fn stop(&mut self) {
        if let Some(old) = self.service.take() {
            // The child may have to remove a partial file. Never wait on it in GPUI.
            std::thread::spawn(move || drop(old));
        }
        self.service_status = None;
        self.progress = None;
        self.busy = false;
    }
}

impl VoidCastStudioView {
    // A one-click lesson opens with no listeners. F8 must still allow
    // explicit audio input without implicitly arming network services.
    fn offline_lesson(&self) -> bool {
        self.beginner_practice && self.net_sync.is_none()
    }

    pub(super) fn refresh_adapters(&mut self, cx: &mut Context<Self>) {
        if self.offline_lesson() || self.network_panel.inspecting {
            return;
        }
        self.network_panel.cancel_ndi_actions();
        self.network_panel.inspecting = true;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async { network::enumerate() })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.network_panel.finish_refresh(result);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn push_ndi_frame(&mut self, frame: &Arc<RenderImage>) {
        if let Some(sender) = &mut self.network_panel.sender {
            sender.push(frame);
        }
    }

    pub(super) fn poll_ndi(&mut self) {
        self.poll_ndi_input();
        if self.drawer != Some(Drawer::Network) || !self.network_panel.section.video()
            || self.preflight.is_some() || !self.desk_active
            || self.network_panel.confirm_send.is_some_and(|(request, _)|
                self.network_panel.ndi_scanning() || !self.network_panel.confirming_send(request)
                    || self.ndi_intent() != request)
        {
            self.network_panel.confirm_send = None;
        }
        let Some(sender) = &mut self.network_panel.sender else {
            return;
        };
        let result = if sender.size == self.workspace.arena.program_size() {
            sender.poll()
        } else {
            Err(self
                .tr(crate::msg::routing::PROGRAM_SIZE_CHANGED_NDI_STOPPED_RESTART)
                .to_owned())
        };
        if let Err(e) = result {
            self.network_panel.sender = None;
            self.network_panel.ndi = Some(e.clone());
            self.flash(e);
        }
    }

    pub(super) fn toggle_ndi_sender(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        if self.wait_for_phones() { return; }
        self.network_panel.confirm_send = None;
        if self.workspace.mode == StudioMode::OnAir {
            self.flash(self.tr(crate::msg::routing::UNLOCK_AIR_FIRST));
            return;
        }
        if self.network_panel.sender.take().is_some() {
            self.network_panel.ndi = Some(self.tr(crate::msg::routing::NDI_OUTPUT_STOPPED).into());
            return;
        }
        if super::beginner_blocks_external_output(self.beginner_practice) {
            self.flash(self.tr(crate::msg::routing::NDI_OUTPUT_LOCKED_DURING_SAFE_PRACTICE));
            return;
        }
        if self.network_panel.ndi_busy || self.network_panel.draft.ndi != self.prefs.network.ndi {
            self.flash(self.tr(crate::msg::routing::APPLY_NDI_ROUTE_WAIT_PROBE));
            return;
        }
        if self.emergency_cut_latched {
            self.flash(self.tr(crate::msg::routing::CANNOT_START_NDI_DURING_EMERGENCY_CUT));
            return;
        }
        if !self.network_panel.can_start_ndi(self.prefs.network.ndi) {
            self.flash(self.tr(crate::msg::routing::REFRESH_VERIFY_SELECTED_ADAPTER_NDI_RUNTIME));
            return;
        }
        self.network_panel.meter.cancel();
        match ndi_output::Sender::start(self.prefs.network.ndi, self.workspace.arena.program_size())
        {
            Ok(s) => {
                self.network_panel.sender = Some(s);
                self.network_panel.ndi = None;
            }
            Err(e) => self.flash(e),
        }
    }

    pub(super) fn apply_ndi(&mut self, probe: bool, cx: &mut Context<Self>) {
        if self.network_panel.ndi_busy {
            return;
        }
        let ip = self.prefs.network.ndi;
        self.network_panel.ndi_busy = true;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { network::configure_ndi(&studio_dir(), ip, probe) })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.network_panel.ndi_busy = false;
                this.network_panel.ndi = match result {
                    Ok(info) => {
                        this.network_panel.inventory.ndi_available = info.ndi_available;
                        // A normal adapter bind returns a configuration path,
                        // not a status that needs to be shown to the operator.
                        probe.then_some(info.message)
                    }
                    Err(e) => Some(e),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn restart_transfer(&mut self) {
        if self.offline_lesson() {
            return;
        }
        self.network_panel.stop();
        let routes = self.prefs.network;
        self.network_panel.failure = None;
        let key = std::env::var_os("VOIDCAST_ASSET_PUBLIC_KEY")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| studio_dir().join("transfer.pub"));
        if !key.is_file() {
            self.network_panel.failure = Some(format!(
                "{}   {}",
                self.tr(crate::msg::routing::INSTALL_PUBLISHER_KEY_AT),
                key.display()
            ));
            return;
        }
        match Transfer::start(TransferConfig {
            home: studio_dir(),
            download_ip: routes.download,
            lan_ip: routes.lan,
            workers: routes.workers,
            p2p: routes.p2p,
        }) {
            Ok(service) => self.network_panel.service = Some(service),
            Err(err) => self.network_panel.failure = Some(err),
        }
    }

    fn begin_transfer(&mut self, file: &Path) {
        if self.network_panel.busy {
            return;
        }
        if self.network_panel.service.is_none() {
            self.restart_transfer();
        }
        if let Some(service) = &mut self.network_panel.service {
            self.network_panel.completed = None;
            self.network_panel.failure = None;
            match service.fetch(file) {
                Ok(()) => self.network_panel.busy = true,
                Err(e) => self.network_panel.failure = Some(e),
            }
        }
    }

    fn prompt_manifest(&mut self, cx: &mut Context<Self>) {
        if self.network_panel.draft != self.prefs.network {
            self.flash(self.tr(crate::msg::routing::APPLY_DISCARD_PENDING_ROUTE_CHANGES_FIRST));
            cx.notify();
            return;
        }
        let path = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                self.tr(crate::msg::routing::OPEN_SIGNED_VOIDASSET_JSON)
                .into(),
            ),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = path.await else {
                return;
            };
            let Some(file) = paths.first() else {
                return;
            };
            let _ = view.update(cx, |this, cx| {
                this.begin_transfer(file);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn poll_transfer(&mut self, cx: &mut Context<Self>) {
        for _ in 0..16 {
            let Some(event) = self.network_panel.service.as_mut().and_then(Transfer::poll) else {
                break;
            };
            match event {
                Event::Ready(msg) => self.network_panel.service_status = Some(msg),
                Event::Progress { source, done, size } => {
                    self.network_panel.progress = Some((source, done, size))
                }
                Event::Done { source, path, size } => {
                    self.network_panel.completed = Some((path, source, size));
                    self.network_panel.busy = false;
                    self.network_panel.progress = None;
                    self.flash(self.tr(crate::msg::routing::VERIFIED_OPEN_F8_SHARING_FILES_STAGE));
                }
                Event::Error(reason) => {
                    let e = match reason {
                        Failure::PublisherKey => {
                            self.tr(crate::msg::routing::TRANSFER_KEY_REQUIRED).into()
                        }
                        Failure::ManifestVersion => {
                            self.tr(crate::msg::routing::TRANSFER_REISSUE).into()
                        }
                        Failure::SignatureMismatch => {
                            self.tr(crate::msg::routing::TRANSFER_MISMATCH).into()
                        }
                        Failure::OutdatedHelper => {
                            self.tr(crate::msg::routing::TRANSFER_UPDATE).into()
                        }
                        Failure::Detail(message) => message,
                    };
                    self.network_panel.failure = Some(e.clone());
                    self.network_panel.progress = None;
                    self.network_panel.busy = false;
                    self.flash(e);
                }
                Event::Stopped => {
                    self.network_panel.stop();
                    if self.network_panel.failure.is_none() {
                        self.network_panel.failure =
                            Some(self.tr(crate::msg::routing::TRANSFER_SERVICE_STOPPED).into());
                    }
                }
            }
            cx.notify();
        }
    }

    fn bind_network(&mut self, cfg: NetworkSettings) {
        #[cfg(windows)]
        self.local_status.disconnect();
        self.disconnect_dj_link();
        self.net_sync.take();
        let hub = RealNetSyncHub::start_routed(cfg.dj, cfg.control);
        self.net_snapshot = hub.poll_snapshot();
        self.dj_coach.prime(&self.net_snapshot.decks);
        self.net_sync = Some(hub);
        self.net_snapshot.discard_controls();
    }

    fn apply_routes(&mut self, cx: &mut Context<Self>) {
        if self.offline_lesson() {
            return;
        }
        let cfg = self.network_panel.draft;
        let previous = self.prefs.network;
        if self.workspace.mode == StudioMode::OnAir
            || self.network_panel.busy
            || self.network_panel.ndi_busy
        {
            self.flash(self.tr(crate::msg::routing::UNLOCK_AIR_FINISH_ACTIVE_TRANSFERS_PROBES));
            return;
        }
        if cfg.ndi != previous.ndi
            && (self.network_panel.sender.is_some() || self.network_panel.ndi_input.busy())
        {
            self.flash(self.tr(crate::msg::routing::STOP_NDI_INPUT_OUTPUT_BEFORE_CHANGING));
            return;
        }
        if !cfg.valid() {
            self.flash(self.tr(crate::msg::routing::SELECT_PRIVATE_LAN_IPV4_ADDRESS));
            return;
        }
        if self.network_panel.inspecting {
            self.flash(self.tr(crate::msg::routing::WAIT_INTERFACE_DISCOVERY_FINISH));
            return;
        }
        if let Some(ip) = cfg.missing(&self.network_panel.inventory) {
            self.flash(format!(
                "{ip}   ·   {}",
                self.tr(crate::msg::routing::ADAPTER_OFFLINE_REFRESH_SELECT_ANOTHER_ADDRESS)
            ));
            return;
        }
        let rebind = self.net_sync.is_none()
            || cfg.dj != previous.dj || cfg.control != previous.control || previous == cfg;
        if rebind {
            if self.workspace.arena.pro_link.lock_to_master_bpm {
                self.flash(self.tr(crate::msg::routing::TURN_OFF_LINK_BEFORE_REBINDING_LISTENERS));
                return;
            }
            let prior = self.net_snapshot.ports.clone();
            self.bind_network(cfg);
            let ports = &self.net_snapshot.ports;
            let was_lost = |old: &crate::real_net_sync::PortBindStatus,
                            new: &crate::real_net_sync::PortBindStatus| {
                old.is_listening() && !new.is_listening()
            };
            if was_lost(&prior.osc_7000, &ports.osc_7000)
                || was_lost(&prior.artnet_6454, &ports.artnet_6454)
            {
                self.bind_network(previous);
                self.flash(self.tr(crate::msg::routing::LISTENER_FAILED_RELOADED_PREVIOUS_ROUTES));
                return;
            }
        }
        self.prefs.network = cfg;
        let saved = self.save_applied_preferences();
        if cfg.p2p {
            self.restart_transfer();
        } else {
            self.network_panel.stop();
            self.network_panel.failure = None;
        }
        if cfg.ndi != previous.ndi {
            self.network_panel.ndi_input.forget_sources();
            self.network_panel.confirm_send = None;
        }
        if cfg.ndi != previous.ndi
            || (!cfg.ndi.is_unspecified() && self.network_panel.sender.is_none()
                && !self.network_panel.ndi_input.busy())
        {
            self.apply_ndi(false, cx);
        }
        if saved {
            self.flash(self.tr(crate::msg::routing::ROUTES_APPLIED_CHECK_EACH_SERVICE_BELOW));
        }
    }

    fn route_name(&self, route: Route) -> (&'static str, &'static str) {
        match route {
            Route::Download => (self.tr(crate::msg::routing::DOWNLOADS_HUB), "HTTPS / RNDIS"),
            Route::Dj => (
                self.tr(crate::msg::routing::DJ_LISTENERS),
                "Pro DJ Link / StageLinQ",
            ),
            Route::Control => (self.tr(crate::msg::routing::SHOW_CONTROL), "OSC / Art-Net"),
            Route::Lan => (self.tr(crate::msg::routing::LAN_SHARING), "P2P · IPv4"),
            Route::Ndi => (self.tr(crate::msg::routing::NDI_VIDEO), self.tr(crate::msg::routing::INPUT_OUTPUT)),
        }
    }

    pub(super) fn route_label(&self, route: Route, ip: Ipv4Addr) -> String {
        if ip.is_unspecified() {
            return match route {
                Route::Control | Route::Dj => self.tr(crate::msg::routing::ALL_INTERFACES),
                Route::Download => self.tr(crate::msg::routing::SYSTEM_ROUTE),
                _ => self.tr(crate::msg::routing::AUTOMATIC),
            }
            .into();
        }
        self.network_panel
            .inventory
            .adapters
            .iter()
            .find(|a| a.ip == ip)
            .map(|a| format!("{}   ·   {ip}", a.name))
            .unwrap_or_else(|| format!("{ip}   ·   {}", self.tr(crate::msg::routing::UNAVAILABLE)))
    }

    pub(super) fn network_card(&self) -> Div {
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p(px(CARD_PAD))
            .gap(px(8.))
            .rounded(px(8.))
            .bg(to_gpui_rgb(self.theme.palette.arena_well()))
    }

    pub(super) fn network_picker(
        &self,
        id: impl Into<SharedString>,
        selected: String,
        width: f32,
        changed: bool,
        cx: &App,
    ) -> Button {
        let p = self.theme.palette;
        // Button::label is non-shrinking. Keep the variable source name in
        // its own ellipsis box so the chevron and adjacent controls never move.
        let id: SharedString = id.into();
        Button::new(id)
            .custom(Self::button_variant(
                cx,
                p.arena_control(),
                p.arena_text(),
                Some(if changed {
                    p.arena_teal_bright()
                } else {
                    p.arena_seam()
                }),
            ))
            .small()
            .w(px(width))
            .h(px(30.))
            .child(
                h_flex()
                    .w(px(width - 32.))
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(crate::theme::compact_px(13.))
                            .child(selected),
                    )
                    .child(icon_svg("icons/chevron-down.svg", px(14.), p.arena_muted())),
            )
    }

    fn render_route_row(&self, route: Route, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let state = &self.network_panel;
        let (label, hint) = self.route_name(route);
        let current = route.ip(state.draft);
        let mut choices = vec![(
            Ipv4Addr::UNSPECIFIED,
            self.route_label(route, Ipv4Addr::UNSPECIFIED),
        )];
        for adapter in &state.inventory.adapters {
            if route == Route::Lan && !adapter.ip.is_private() {
                continue;
            }
            choices.push((
                adapter.ip,
                format!("{}/{}   ·   {}", adapter.ip, adapter.prefix, adapter.name),
            ));
        }
        let view = cx.weak_entity();
        let selected = self.route_label(route, current);
        let changed = current != route.ip(self.prefs.network);
        let width = self.route_picker_width(386.);
        let menu_return = self.focus_handle.clone();
        let menu = self
            .network_picker(format!("choose-{route:?}"), selected, width, changed, cx)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.action_context(menu_return.clone());
                menu = menu.min_w(px(386.)).max_w(px(540.)).scrollable(true);
                for (ip, text) in &choices {
                    let view = view.clone();
                    let ip = *ip;
                    menu = menu.item(
                        network_choice(text.clone())
                            .checked(ip == current)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if this.drawer == Some(Drawer::Network)
                                        && matches!(this.network_panel.section, Section::All | Section::Adapters)
                                        && !this.offline_lesson()
                                        && route.ip(this.network_panel.draft) == current
                                    {
                                        this.cancel_settings_actions();
                                        route.assign(&mut this.network_panel.draft, ip);
                                    }
                                    this.focus_handle.focus(window);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
        let current_label = if changed {
            self.tr(crate::msg::shared::PENDING).to_owned()
        } else {
            let ip = route.ip(self.prefs.network);
            if ip.is_unspecified() {
                self.tr(crate::msg::shared::AUTO).into()
            } else {
                ip.to_string()
            }
        };
        network_row()
            .min_h(px(56.))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(self.heading(label))
                    .child(self.body_text(hint)),
            )
            .child(menu)
            .when(route == Route::Dj, |row| {
                let active = self.workspace.arena.pro_link.lock_to_master_bpm;
                let caption = if active {
                    self.tr(crate::msg::shared::STOP_LINK)
                } else if changed {
                    self.tr(crate::msg::shared::PENDING)
                } else {
                    self.tr(crate::msg::routing::START_LINK)
                };
                row.child(
                    self.keycap("routes-link", caption, active)
                        .w(px(136.))
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.workspace.arena.pro_link.lock_to_master_bpm
                                && this.prefs.network.dj != this.network_panel.draft.dj
                            {
                                this.flash(this.tr(crate::msg::routing::APPLY_DJ_ADAPTER_FIRST));
                                cx.notify();
                            } else {
                                this.toggle_dj_link(cx);
                            }
                        })),
                )
            })
            .when(route != Route::Dj, |row| row.child(
                self.body_text(current_label)
                    .w(px(136.))
                    .flex_shrink_0()
                    .text_right()
                    .font_family(crate::theme::mono_family())
                    .text_color(to_gpui_rgb(if changed {
                        p.arena_teal_bright()
                    } else {
                        p.arena_muted()
                    })),
            ))
    }

    fn interface_card(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let state = &self.network_panel;
        let dirty = state.draft != self.prefs.network;
        let locked = self.workspace.mode == StudioMode::OnAir;
        let mut adapters = self.network_card().child(
            network_row()
                .flex_wrap()
                .child(self.heading(self.tr(crate::msg::routing::INTERFACE_ROUTING)))
                .child(self.body_text(format!("IPv4 · {}", state.inventory.adapters.len())))
                .child(div().flex_1())
                .child(
                    self.keycap(
                        "reload-adapters",
                        if state.inspecting {
                            self.tr(crate::msg::shared::CHECKING)
                        } else {
                            self.tr(crate::msg::routing::REFRESH)
                        },
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.refresh_adapters(cx))),
                )
                .child(
                    self.keycap("routes-reset", self.tr(crate::msg::routing::DISCARD), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.network_panel.draft = this.prefs.network;
                            cx.notify();
                        })),
                )
                .child(
                    self.keycap(
                        "apply-routes",
                        if locked {
                            self.tr(crate::msg::routing::AIR_LOCKED)
                        } else if dirty {
                            self.tr(crate::msg::shared::APPLY_PROGRAM)
                        } else {
                            self.tr(crate::msg::routing::REBIND)
                        },
                        dirty,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus_handle.focus(window);
                        this.apply_routes(cx);
                        cx.notify();
                    })),
                ),
        );
        if let Some(err) = &state.inventory_error {
            adapters = adapters.child(
                self.body_text(self.adapter_error(err).to_owned())
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        let mut routes = v_flex().w_full().min_w_0().flex_shrink_0();
        for route in Route::ALL {
            routes = routes.child(self.render_route_row(route, cx));
        }
        let mut options = network_row()
            .items_center()
            .child(self.heading(self.tr(crate::msg::routing::DOWNLOAD_WORKERS)));
        for (label, delta) in [("−", -1i16), ("+", 1)] {
            if delta == 1 {
                options = options.child(
                    div()
                        .w(px(30.))
                        .text_center()
                        .font_family(crate::theme::mono_family())
                        .child(state.draft.workers.to_string()),
                );
            }
            options = options.child(
                self.keycap(format!("thread-{delta}"), label, false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let cfg = &mut this.network_panel.draft;
                        cfg.workers = (i16::from(cfg.workers) + delta).clamp(1, 16) as u8;
                        cx.notify();
                    })),
            );
        }
        options = options
            .child(
                self.body_text(self.tr(crate::msg::routing::N_116_WHEN_RANGE_REQUESTS_ARE_SUPPORTED))
                .flex_1()
                .min_w_0()
                .whitespace_normal(),
            )
            .child(
                self.keycap(
                    "share-enabled",
                    if state.draft.p2p {
                        self.tr(crate::msg::routing::LAN_SHARING_2)
                    } else {
                        self.tr(crate::msg::routing::LAN_SHARING_OFF)
                    },
                    state.draft.p2p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.network_panel.draft.p2p = !this.network_panel.draft.p2p;
                    cx.notify();
                })),
            );
        let ports = &self.net_snapshot.ports;
        let mut port_row = network_row()
            .flex_wrap()
            .gap(px(12.))
            .child(self.body_text(self.tr(crate::msg::routing::LISTENERS)));
        let dj = self.workspace.arena.pro_link.lock_to_master_bpm;
        for (name, port, enabled) in [
            ("DJ 50000", &ports.prolink_50000, dj),
            ("50001", &ports.prolink_50001, dj),
            ("50002", &ports.prolink_50002, dj),
            ("SLQ 51337", &ports.stagelinq_51337, dj),
            ("OSC 7000", &ports.osc_7000, self.net_sync.is_some()),
            ("DMX 6454", &ports.artnet_6454, self.net_sync.is_some()),
        ] {
            if !enabled {
                continue;
            }
            let color = if port.is_listening() {
                p.arena_teal_bright()
            } else {
                p.arena_red()
            };
            port_row = port_row.child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(5.))
                    .child(led_dot(true, color, p))
                    .child(
                        self.body_text(name)
                            .font_family(crate::theme::mono_family()),
                    ),
            );
        }
        adapters.child(routes).child(options)
            .child(self.body_text(self.tr(crate::msg::routing::USE_TRUSTED_LAN_ONLY_VERIFIED_FILES)))
            .child(port_row)
    }

    fn ndi_intent(&self) -> NdiIntent {
        NdiIntent {
            project: self.workspace.arena.project_generation,
            size: self.workspace.arena.program_size(),
            delay: self.prefs.output_delay_ms,
            ip: self.prefs.network.ndi,
            sessions: self.output_sessions(),
            input: self.gpu.live_input_layer(),
            picture: self.output_picture(),
            layers: super::output_settings::OutputLayers::capture(&self.workspace),
        }
    }

    fn press_ndi_send(&mut self, request: NdiIntent, stop: Option<u64>, confirm: bool, cx: &App) {
        use crate::workspace::{delay_memory, valid_ndi_size, MAX_DELAY_BYTES};
        if self.drawer != Some(Drawer::Network)
            || !self.network_panel.section.video()
            || self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.network_panel.ndi_session() != stop
        {
            return;
        }
        self.output_settings.cancel();
        // A disappearing sender cannot turn a queued Stop into Start.
        if stop.is_some() {
            self.toggle_ndi_sender();
            return;
        }
        if self.pending_program_edit(cx) {
            self.network_panel.confirm_send = None;
            return;
        }
        if request != self.ndi_intent()
            || self.beginner_practice
            || self.emergency_cut_latched
            || self.show_guard.reviewing()
            || self.show_panel.busy()
            || self.workspace.arena.take_active
            || self.workspace.arena.freeze_hold
            || self.gpu.waiting_for_scene()
            || !self.output_frame_ready()
        {
            self.network_panel.confirm_send = None;
            self.flash(self.tr(crate::msg::routing::WAIT_STABLE_PICTURE_BEFORE_SENDING));
            return;
        }
        if !valid_ndi_size(request.size)
            || delay_memory(request.size, request.delay) > MAX_DELAY_BYTES
        {
            self.network_panel.confirm_send = None;
            self.flash(self.tr(crate::msg::routing::USE_EVEN_WIDTH_CHECK_DELAY_BUFFER));
            return;
        }
        if request.ip != self.network_panel.draft.ndi || self.network_panel.ndi_scanning()
            || !self.network_panel.can_start_ndi(request.ip)
        {
            self.network_panel.confirm_send = None;
            self.flash(self.tr(crate::msg::routing::REFRESH_APPLY_NDI_INTERFACE_FIRST));
            return;
        }
        if !confirm || !self.network_panel.confirming_send(request) {
            self.network_panel.confirm_send = Some((request, Instant::now()));
            return;
        }
        if self.network_panel.confirm_send.is_some_and(|(_, time)| time.elapsed() >= Duration::from_millis(350)) {
            self.toggle_ndi_sender();
        }
    }

    pub(super) fn adapter_error<'a>(&self, error: &'a str) -> &'a str {
        if error.starts_with("Missing voidcast-network") {
            self.tr(crate::msg::routing::NETWORK_COMPONENT_MISSING_REPAIR_INSTALLATION_THEN)
        } else if error.to_ascii_lowercase().contains("timed out") {
            self.tr(crate::msg::routing::ADAPTER_CHECK_TIMED_OUT_TRY_REFRESH)
        } else if error.is_empty() || error.starts_with("voidcast-network:")
            || error.starts_with("Network helper ") || error.starts_with("Invalid network helper ")
        {
            self.tr(crate::msg::routing::CANT_READ_ADAPTERS_CHECK_NETWORK_COMPONENT)
        } else {
            error
        }
    }

    // Keep the paired port labels aligned at all text densities, both
    // in Settings and in F8. A longer translation can ask for extra room.
    pub(super) fn ndi_port_label(&self, text: &'static str) -> Div {
        self.heading(text)
            .min_w(crate::theme::ui_px(14.) * 7.1)
            .whitespace_nowrap()
            .flex_shrink_0()
    }

    fn ndi_output_card(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.network_panel;
        let title = if state.ndi_scanning() {
            self.tr(crate::msg::shared::CHECKING)
        } else if state.inventory_error.is_some() {
            self.tr(crate::msg::routing::REFRESH_ADAPTERS)
        } else if state.inventory.ndi_available {
            self.tr(crate::msg::routing::RUNTIME_READY)
        } else {
            self.tr(crate::msg::routing::REFRESH_AFTER_INSTALLATION)
        };
        let mut card = self.network_card().child(
            network_row()
                .child(self.ndi_heading("f8", self.tr(crate::msg::routing::SEND_RECEIVE)))
                .child(self.body_text(title).min_w_0().flex_1())
                .child(self.ndi_links("f8", cx))
                .child(
                    self.keycap("ndi-refresh", self.tr(crate::msg::shared::REFRESH), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.workspace.mode == StudioMode::Authoring && !this.beginner_practice {
                                this.refresh_adapters(cx);
                                cx.notify();
                            }
                        })),
                ),
        );
        if let Some(error) = state.inventory_error.as_deref().filter(|_| !state.ndi_scanning()) {
            card = card.child(self.body_text(self.adapter_error(error).to_owned())
                .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())));
        }
        if state.inventory.ndi_available || state.ndi_input.busy() || state.sender.is_some() {
            let request = self.ndi_intent();
            let stop = state.ndi_session();
            let blocked = stop.is_none() && self.pending_program_edit(cx);
            let confirm = !blocked && stop.is_none() && state.confirming_send(request);
            let format = self.output_format_label();
            let label = self.local_output_label(super::output_settings::Channel::Ndi);
            let verb = if stop.is_some() {
                self.tr(crate::msg::shared::STOP_SENDING)
            } else if confirm {
                self.tr(crate::msg::routing::CONFIRM_SEND)
            } else {
                self.tr(crate::msg::routing::SEND_PROGRAM)
            };
            let send = self.keycap("ndi-send", verb, stop.is_some() || confirm);
            let send = if blocked {
                send.opacity(0.5).cursor_default()
            } else {
                let gesture = if let Some(session) = stop {
                    SendGesture::Stop(session)
                } else {
                    let issued = state.confirm_send.filter(|_| confirm).map(|c| c.1);
                    SendGesture::Start(request, issued)
                };
                send.checked_press(gesture, cx, move |this, _, _, cx| {
                    this.press_ndi_send(request, stop, confirm, cx);
                })
            };
            card = card.child(self.ndi_input_controls(cx)).child(
                network_row()
                    .child(
                        self.ndi_port_label(self.tr(crate::msg::routing::VIDEO_OUTPUT)),
                    )
                    .child(
                        self.body_text(format!("{label}  ·  {format}"))
                            .min_w_0()
                            .flex_1(),
                    )
                    .child(send),
            );
            if blocked {
                let note = self.tr(crate::msg::routing::APPLY_RESET_PROGRAM_CHANGES_SETTINGS_BEFORE);
                card = card.child(
                    self.body_text(note)
                        .text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())),
                );
            }
            if confirm || stop.is_some() {
                let adapter = if request.ip.is_unspecified() {
                    self.tr(crate::msg::routing::AUTOMATIC_INTERFACE).to_owned()
                } else {
                    request.ip.to_string()
                };
                let detail = if confirm {
                    self.tr(crate::msg::routing::CONFIRM_MAKE_PROGRAM_VISIBLE_LAN)
                } else {
                    self.tr(crate::msg::routing::LOCAL_SENDER)
                };
                card = card.child(self.body_text(format!("{detail}  ·  VoidCast Program  ·  {adapter}")));
            }
            if let Some(status) = self.ndi_delivery_note() {
                card = card.child(status);
            }
            if let Some(note) = self.output_picture_note() {
                card = card.child(self.body_text(note).text_color(to_gpui_rgb(self.theme.palette.arena_amber_text())));
            }
        } else if !state.ndi_scanning() && state.inventory_error.is_none() {
            card = card.child(self.body_text(self.tr(crate::msg::routing::INSTALL_RUNTIME_PREVIEW_NETWORK_VIDEO_ROUTE)));
        }
        if let Some(note) = &state.ndi {
            card = card.child(self.body_text(note.clone()));
        }
        card.child(self.ndi_measurements(cx))
            .child(self.body_text("NDI® is a registered trademark of Vizrt NDI AB."))
    }

    fn transfer_card(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let state = &self.network_panel;
        let mut tools = network_row()
            .child(self.heading(self.tr(crate::msg::routing::SIGNED_MEDIA)))
            .child(div().flex_1())
            .child(
                self.keycap(
                    "open-studio-data",
                    self.tr(crate::msg::routing::SETTINGS_FOLDER),
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let folder = studio_dir();
                    match std::fs::create_dir_all(&folder) {
                        Ok(()) => cx.open_with_system(&folder),
                        Err(e) => this.flash(e.to_string()),
                    }
                })),
            );
        if state.busy {
            tools = tools.child(
                self.keycap("cancel-asset", self.tr(crate::msg::routing::CANCEL), false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.network_panel.stop();
                        if this.prefs.network.p2p {
                            this.restart_transfer();
                        }
                        this.flash(this.tr(crate::msg::routing::DOWNLOAD_CANCELLED));
                        cx.notify();
                    })),
            );
        } else {
            tools = tools.child(
                self.keycap(
                    "open-manifest",
                    self.tr(crate::msg::routing::OPEN_MANIFEST_DOWNLOAD),
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.prompt_manifest(cx))),
            );
        }
        let mut transfer = self.network_card().child(tools).child(self.body_text(self.tr(crate::msg::routing::OPEN_VOIDASSET_JSON_FILE_PUT_TRANSFER)));
        if let Some(status) = &state.service_status {
            transfer = transfer.child(self.body_text(status.clone()));
        }
        if let Some(err) = &state.failure {
            transfer = transfer.child(
                self.body_text(err.clone())
                    .text_color(to_gpui_rgb(p.arena_amber_text())),
            );
        }
        if let Some((source, done, size)) = &state.progress {
            let ratio = (*done as f32 / (*size).max(1) as f32).clamp(0., 1.);
            transfer = transfer
                .child(self.body_text(format!(
                    "{}    {} / {}",
                    source.to_uppercase(),
                    format_bytes(*done),
                    format_bytes(*size)
                )))
                .child(
                    div()
                        .h(px(5.))
                        .w_full()
                        .bg(to_gpui_rgb(p.arena_control()))
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(ratio))
                                .bg(to_gpui_rgb(p.arena_teal())),
                        ),
                );
        } else if state.busy {
            transfer = transfer.child(
                self.body_text(self.tr(crate::msg::routing::CHECKING_SIGNATURE_CACHE)),
            );
        }
        if let Some((path, source, size)) = &state.completed {
            let media = path.clone();
            let name = media.file_name().unwrap_or_default().to_string_lossy();
            let summary = format!(
                "{}   ·   {}   ·   {}",
                source.to_uppercase(),
                format_bytes(*size),
                short_filename(&name)
            );
            let reveal = media.clone();
            transfer = transfer.child(
                network_row()
                    .child(self.body_text(summary).min_w_0().flex_1().truncate())
                    .child(
                        self.keycap("reveal-asset", self.tr(crate::msg::routing::REVEAL), false)
                            .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
                    )
                    .child(
                        self.keycap(
                            "stage-asset",
                            self.tr(crate::msg::routing::STAGE_FREE_SLOT),
                            true,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.show_drawer(None, window, cx);
                                this.load_file_into_slot(&media);
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        transfer
    }

    pub(super) fn open_routes_at(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drawer != Some(Drawer::Network) {
            self.show_drawer(Some(Drawer::Network), window, cx);
        }
        if self.drawer != Some(Drawer::Network) {
            return;
        }
        if self.settings_tool {
            self.clear_settings_search(window, cx);
            self.cancel_settings_actions();
            self.focus_handle.focus(window);
        }
        self.set_route_section(section, cx);
    }

    fn set_route_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.drawer != Some(Drawer::Network)
            || self.offline_lesson()
            || self.network_panel.section == section
        {
            return;
        }
        // Never retain a transport approval or temporarily opened monitor
        // across tabs. Explicitly routed sources stay live.
        self.network_panel.section = section;
        self.cancel_settings_actions();
        if self.settings_tool {
            self.mark_setting_change();
        }
        if !section.video() {
            #[cfg(windows)]
            if self.network_panel.capture.monitoring_only() {
                self.network_panel.capture.stop(&mut self.gpu);
            }
            self.poll_ndi_input();
        }
        if !section.audio() {
            self.stop_click_preview();
            #[cfg(any(windows, target_os = "macos"))]
            self.close_audio_monitor();
        }
        cx.notify();
    }

    pub(super) fn route_sections(&self, cx: &mut Context<Self>) -> Div {
        use Section::*;
        if self.offline_lesson() {
            return div();
        }
        let mut row = h_flex().w_full().items_center().gap(px(6.))
            .px(px(GUTTER)).pt(px(12.)).flex_shrink_0();
        let video = if spout::SUPPORTED { self.tr(crate::msg::routing::VIDEO_NDI_SPOUT) }
            else { self.tr(crate::msg::routing::VIDEO_NDI) };
        for (tab, label) in [
            (All, self.tr(crate::msg::shared::ALL)),
            (Audio, self.tr(crate::msg::shared::AUDIO_BEAT)),
            (Video, video),
            (Adapters, self.tr(crate::msg::shared::INTERFACES)),
            (Sharing, self.tr(crate::msg::shared::SHARING_FILES)),
        ] {
            let selected = tab == self.network_panel.section;
            let active = tab == Video && (self.network_panel.ndi_live()
                || self.network_panel.ndi_input.routed_layer().is_some()
                || self.network_panel.spout.output_live()
                || self.network_panel.spout.reserved_layer().is_some());
            let label = if active { format!("●  {label}") } else { label.to_owned() };
            row = row.child(
                self.keycap(format!("f8-section-{tab:?}"), label, selected)
                    .h(px(31.)).min_w_0().px(px(10.))
                    .when(tab != All, |b| b.flex_grow())
                    .on_click(cx.listener(move |this, _, _, cx| this.set_route_section(tab, cx))),
            );
        }
        row
    }

    pub(super) fn route_picker_width(&self, normal: f32) -> f32 {
        if self.settings_tool && self.drawer == Some(Drawer::Network) {
            let compact = (NETWORK_CARD_WIDTH - self.settings_body_width()).max(0.);
            (normal - compact).max(174.)
        } else {
            normal
        }
    }

    pub(super) fn render_routes(&self, cx: &mut Context<Self>) -> Div {
        self.render_route_content(cx)
            .w(px(NETWORK_DRAWER_WIDTH - DRAWER_BORDER))
            .px(px(GUTTER))
            .py(px(14.))
    }

    pub(super) fn render_route_content(&self, cx: &mut Context<Self>) -> Div {
        let page = if self.offline_lesson() {
            Section::Audio
        } else {
            self.network_panel.section
        };
        let mut rows = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap(px(12.))
            .text_size(crate::theme::ui_px(13.));
        if page.audio() {
            if self.starter_mode() && page == Section::Audio {
                use metronome::starter::Beat;
                // Do not claim an audio input exists when a DJ deck or timecode
                // owns the clock, or instruct the user to re-arm a running follower.
                let hint = match self.starter_clock().beat {
                    Beat::Setup => Some(crate::msg::practice::STARTER_AUDIO_GUIDE),
                    Beat::Ready => Some(crate::msg::practice::STARTER_AUDIO_READY),
                    Beat::Timecode => Some(crate::msg::practice::STARTER_EXTERNAL_HINT),
                    Beat::Dj | Beat::Listening | Beat::Holding | Beat::Audio => None,
                };
                if let Some(hint) = hint {
                    rows = rows.child(self.body_text(self.tr(hint)).w_full());
                }
            }
            rows = rows.child(self.render_metronome(cx));
            #[cfg(any(windows, target_os = "macos"))]
            {
                rows = rows.child(self.render_audio_input(cx).w_full().min_w_0().flex_shrink_0());
            }
            if !self.offline_lesson() {
                rows = rows.child(self.render_audio_processing(cx).w_full().min_w_0().flex_shrink_0());
            }
        }
        if self.offline_lesson() {
            return rows.child(self.body_text(self.tr(crate::msg::routing::PRACTICE_LEAVES_DJ_OSC_SHARING_PORTS)));
        }
        if page.video() {
            rows = rows.child(self.ndi_output_card(cx));
            #[cfg(windows)]
            {
                rows = rows.child(self.render_capture(cx));
            }
            rows = rows.child(self.render_spout(cx));
        }
        if matches!(page, Section::All | Section::Adapters) {
            rows = rows.child(self.interface_card(cx));
        }
        if matches!(page, Section::All | Section::Sharing) {
            #[cfg(windows)]
            {
                rows = rows.child(self.render_local_status(cx));
            }
            rows = rows.child(self.transfer_card(cx));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_refresh_invalidates_stale_adapter_choices() {
        let ip = Ipv4Addr::new(192, 168, 1, 2);
        let mut panel = NetworkPanel::new(NetworkSettings::default());
        let online = Inventory {
            adapters: vec![network::Adapter {
                name: "fixture".into(),
                ip,
                prefix: 24,
                index: 4,
            }],
            ndi_available: true,
        };
        panel.finish_refresh(Ok(online));
        assert!(panel.can_start_ndi(ip));
        assert!(!panel.can_start_ndi(Ipv4Addr::new(192, 168, 1, 3)));
        panel.inspecting = true;
        assert!(!panel.can_start_ndi(ip));
        panel.finish_refresh(Err("fixture".into()));
        assert!(panel.inventory.adapters.is_empty());
        assert!(!panel.can_start_ndi(ip));
        panel.finish_refresh(Ok(Inventory {
            adapters: vec![],
            ndi_available: true,
        }));
        assert!(!panel.can_start_ndi(ip));
        assert!(panel.can_start_ndi(Ipv4Addr::UNSPECIFIED));
    }

    #[test]
    fn a_send_confirmation_expires_and_is_bound_to_the_reviewed_program() {
        let intent = NdiIntent {
            project: 3,
            size: [1920, 1080],
            delay: 0,
            ip: Ipv4Addr::UNSPECIFIED,
            sessions: on_air::Sessions::default(),
            input: None,
            picture: super::output_settings::Picture::Program,
            layers: Default::default(),
        };
        let mut panel = NetworkPanel::new(NetworkSettings::default());
        assert!(!panel.confirming_send(intent));
        panel.confirm_send = Some((intent, Instant::now()));
        assert!(panel.confirming_send(intent));
        panel.draft.ndi = Ipv4Addr::LOCALHOST;
        // Switching settings tabs disarms the send, not the route edit.
        panel.cancel_ndi_actions();
        assert!(!panel.confirming_send(intent));
        assert_eq!(panel.draft.ndi, Ipv4Addr::LOCALHOST);
        panel.confirm_send = Some((intent, Instant::now()));
        assert!(panel.confirming_send(intent));
        for changed in [
            NdiIntent { project: 4, ..intent },
            NdiIntent { size: [1080, 1920], ..intent },
            NdiIntent { delay: 100, ..intent },
            NdiIntent { ip: Ipv4Addr::LOCALHOST, ..intent },
            NdiIntent { sessions: on_air::Sessions::test_stage(5), ..intent },
            NdiIntent { input: Some(STAGE_LAYERS[0]), ..intent },
            NdiIntent { picture: super::output_settings::Picture::Black, ..intent },
        ] {
            assert!(!panel.confirming_send(changed));
        }
        panel.confirm_send = Some((intent, Instant::now() - Duration::from_secs(5)));
        assert!(!panel.confirming_send(intent));
    }

    #[test]
    fn downloaded_names_are_shortened_on_character_boundaries() {
        assert_eq!(short_filename("片段.mov"), "片段.mov");
        assert_eq!(
            short_filename("A春夏秋冬春夏秋冬春夏秋冬.mov"),
            "A春夏秋冬春夏秋冬春夏秋…"
        );
    }
}
