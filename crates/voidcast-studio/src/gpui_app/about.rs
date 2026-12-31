//! Information and short-lived diagnostics for this process. No show or
//! preferences file can enable developer options.
use super::*;
use gpui_component::tooltip::Tooltip;

#[derive(Default)]
pub(super) struct Lab {
    enabled: bool,
    confirm: Option<(Instant, u64)>,
    trace: bool,
    detail_until: Option<Instant>,
    copied: Option<Instant>,
    samples: [f32; 32],
    count: usize,
    next: usize,
    previous: Option<Instant>,
    last_report: Option<Instant>,
    diagnostic: String,
}

fn version() -> String {
    let edition = "Community";
    let platform = match std::env::consts::OS {
        "macos" => "macOS", "windows" => "Windows", other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64"=>"x64", "aarch64"=>"ARM64", other=>other
    };
    format!("VoidCast {edition} {} · {platform} {arch}", env!("CARGO_PKG_VERSION"))
}

fn usable(start: Instant, now: Instant, project: u64, current: u64) -> bool {
    let elapsed = now.saturating_duration_since(start);
    project == current && elapsed >= Duration::from_millis(450) && elapsed < Duration::from_secs(15)
}

fn percent(v: Option<f32>) -> String {
    v.filter(|x| (0.0..=100.0).contains(x)).map(|x|format!("{x:.0}%")).unwrap_or_else(||"—".into())
}

fn temperature(v: Option<f32>) -> String {
    v.filter(|x| x.is_finite()).map(|x|format!("{x:.0}°C")).unwrap_or_else(||"—".into())
}

fn memory(v: Option<(u64,u64)>, compact: bool) -> String {
    match v {
        Some((used,total)) if total > 0 && used<=total => {
            if compact { format!("{:.0}%",100. * used as f64 / total as f64) }
            else { format!("{:.1}/{:.1} GiB", used as f64/1073741824.,total as f64/1073741824.) }
        }
        _ => "—".into(),
    }
}

impl Lab {
    pub(super) fn disarm(&mut self) {
        self.confirm = None;
        self.copied = None;
    }
    fn push(&mut self, now: Instant, render: f32) {
        let Some(previous)=self.previous.replace(now) else {return;};
        let dt=now.saturating_duration_since(previous).as_secs_f32()*1000.;
        if dt > 1000. { self.count=0;self.next=0;self.diagnostic.clear();return; }
        self.samples[self.next]=dt;
        self.count=(self.count+1).min(self.samples.len());
        self.next=(self.next+1)%self.samples.len();
        if self.last_report.is_some_and(|t| now.saturating_duration_since(t)<Duration::from_millis(450)) { return; }
        self.last_report=Some(now);
        let mut sample=self.samples;
        sample[..self.count].sort_by(f32::total_cmp);
        let p95 = sample[(self.count*95).div_ceil(100)-1];
        self.diagnostic=format!("UI p95 {p95:.1} ms   ·   Render {render:.1} ms");
    }
}

impl VoidCastStudioView {
    pub(super) fn open_about_card(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_drawer(Some(Drawer::About),w,cx);
    }
    fn lab_allowed(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring && !self.has_outputs()
            && !self.workspace.tally.structural_locked
            && self.preflight.is_none() && !self.emergency_cut_latched
            && !self.beginner_practice && !self.workspace.arena.take_active
            && !self.show_guard.reviewing() && self.capture_path.is_none()
    }
    pub(super) fn tick_diagnostics(&mut self) {
        let now=Instant::now();
        let lab=&mut self.lab;
        if lab.confirm.is_some_and(|(t,project)| now.saturating_duration_since(t)>=Duration::from_secs(15)
            || project!=self.workspace.arena.project_generation) { lab.disarm(); }
        if !self.lab.enabled && self.lab.confirm.is_none() { return; }
        if !self.lab_allowed() {
            if self.lab.detail_until.is_some() {
                self.gpu.set_monitor_quality(self.prefs.monitor_quality);
            }
            self.lab=Lab::default();
            return;
        }
        if self.lab.detail_until.is_some_and(|until| now>=until || !self.desk_active) {
            self.gpu.set_monitor_quality(self.prefs.monitor_quality);
            self.lab.detail_until=None;
        }
        if self.lab.enabled && self.lab.trace {
            self.lab.push(now,self.gpu.last_render_ms);
        }
    }

    pub(super) fn hardware_strip(&self) -> gpui::Stateful<Div> {
        let s=self.hardware_meter.snapshot(self.resources.snapshot());
        let p=self.theme.palette;
        let width=self.window_size.0;
        let compact=width < 1480.;
        let temp=|v:Option<f32>| if v.is_some() || !compact { format!("  {}",temperature(v)) } else {String::new()};
        let mut row=h_flex().id("desk-hardware").flex_shrink_0().items_center()
            .gap(px(if compact {7.} else {14.})).px(px(if compact {5.} else {10.})).h(px(27.))
            .rounded(px(7.)).bg(to_gpui_rgb(p.arena_well()));
        let mut metrics=vec![
            ("CPU",format!("{}{}",percent(s.cpu_pct),temp(s.cpu_c))),
            ("GPU",format!("{}{}",percent(s.gpu_pct),temp(s.gpu_c))),
            ("RAM",memory(s.ram,true))
        ];
        if s.vram.is_some() && width>=1160. { metrics.push(("VRAM",memory(s.vram,true))); }
        for (key,value) in metrics {
            row=row.child(h_flex().gap(px(4.)).items_center()
                .child(self.body_text(key).text_size(crate::theme::compact_px(10.5)))
                .child(div().text_size(crate::theme::compact_px(11.5))
                    .text_color(to_gpui_rgb(p.arena_text())).font_weight(FontWeight::SEMIBOLD).child(value)));
        }
        let hint=if cfg!(windows) {self.tr(crate::msg::desk::BUSIEST_GPU_ENGINE_CPU_HOTTEST_CORE)} else {self.tr(crate::msg::desk::UNIFIED_MEMORY_NOT_DEDICATED_VRAM_MEANS)};
        let detail=format!("CPU  {}   {}     GPU  {}   {}\nRAM  {}     VRAM  {}\n{hint}",
            percent(s.cpu_pct),temperature(s.cpu_c),percent(s.gpu_pct),temperature(s.gpu_c),
            memory(s.ram,false),memory(s.vram,false));
        row.tooltip(move |w,cx| Tooltip::new(detail.clone()).build(w,cx))
    }

    pub(super) fn render_about(&self, cx:&mut Context<Self>)->gpui::Stateful<Div>{
        let p=self.theme.palette;
        let project=self.workspace.arena.project_generation;
        let build=version();
        let adapter=self.gpu.adapter_name().to_owned();
        let summary=format!("{build}\n{}: {adapter}",self.tr(crate::msg::desk::RENDERER));
        let copied=self.lab.copied.is_some_and(|t|t.elapsed()<Duration::from_secs(2));
        let confirm=self.lab.confirm.is_some();
        let mut body=v_flex().id("about-content").w_full().min_h_0().overflow_y_scroll().p(px(20.)).gap(px(13.))
            .child(h_flex().items_center().gap(px(12.)).w_full().flex_shrink_0()
                .when_some(self.logo_image.clone(),|d,logo|d.child(img(ImageSource::Render(logo)).size(px(44.)).object_fit(ObjectFit::Contain)))
                .child(v_flex().gap(px(3.)).flex_1().min_w_0()
                    .child(self.heading(build).text_size(crate::theme::ui_px(15.)).whitespace_normal())
                    .child(self.body_text(adapter).whitespace_normal()))
                .child(self.keycap("about-copy",if copied {self.tr(crate::msg::shared::COPIED)} else {self.tr(crate::msg::desk::COPY_INFO)},false)
                    .on_click(cx.listener(move |v,_,_,cx|{
                        if v.drawer==Some(Drawer::About) {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(summary.clone()));
                            v.lab.copied=Some(Instant::now());cx.notify();
                        }
                    }))))
            .child(div().w_full().h(px(1.)).bg(to_gpui_rgb(p.border)))
            .child(h_flex().w_full().items_center().gap(px(8.))
                .child(self.heading(self.tr(crate::msg::desk::DEVELOPER_OPTIONS)).flex_1())
                .when(!confirm,|r|r.child(
                    self.keycap("about-dev",if self.lab.enabled {self.tr(crate::msg::desk::DISABLE)}else{self.tr(crate::msg::desk::ENABLE)}, self.lab.enabled)
                        .when(!self.lab_allowed(),|d|d.opacity(0.45).cursor_default())
                        .on_click(cx.listener(move |v,_,_,cx|{
                            if v.drawer!=Some(Drawer::About) || project!=v.workspace.arena.project_generation || !v.lab_allowed() {return;}
                            if v.lab.enabled {
                                if v.lab.detail_until.is_some() {v.gpu.set_monitor_quality(v.prefs.monitor_quality);}
                                v.lab=Lab::default();
                            }else{v.lab.confirm=Some((Instant::now(),project));}
                            cx.notify();
                        }))
                )));
        if !self.lab_allowed(){
            body=body.child(self.body_text(self.tr(crate::msg::desk::STOP_OUTPUT_RETURN_EDITING_USE_DIAGNOSTICS)));
        }else if let Some((started,generation))=self.lab.confirm {
            body=body.child(v_flex().w_full().gap(px(11.)).p(px(14.)).rounded(px(9.))
                .bg(to_gpui_hsla_alpha(p.arena_amber(),0.08))
                .child(self.heading(self.tr(crate::msg::desk::ENABLE_DEVELOPER_OPTIONS)).text_color(to_gpui_rgb(p.arena_amber_text())))
                .child(self.body_text(self.tr(crate::msg::desk::EXPERIMENTAL_FEATURES_MAY_INCREASE_VRAM_USE)).whitespace_normal())
                .child(h_flex().gap(px(8.)).justify_end()
                    .child(self.keycap("about-dev-cancel",self.tr(crate::msg::shared::CANCEL),false)
                        .on_click(cx.listener(|v,_,_,cx|{v.lab.disarm();cx.notify();})))
                    .child(self.keycap("about-dev-confirm",self.tr(crate::msg::desk::ENABLE_SESSION),false)
                        .text_color(to_gpui_rgb(p.arena_amber_text()))
                        .on_click(cx.listener(move |v,ev:&gpui::ClickEvent,_,cx|{
                            if ev.click_count()==1 && v.drawer==Some(Drawer::About) && v.lab_allowed()
                                && v.lab.confirm==Some((started,generation))
                                && usable(started,Instant::now(),generation,v.workspace.arena.project_generation){
                                v.lab.enabled=true;v.lab.disarm();cx.notify();
                            }
                        })))));
        }else if !self.lab.enabled {
            body=body.child(self.body_text(self.tr(crate::msg::desk::INSPECT_FRAME_TIMING_TEST_PREVIEW_LOAD)).whitespace_normal());
        }else{
            let trace=self.lab.trace;
            let detail=self.lab.detail_until.is_some();
            body=body.child(
                v_flex().gap(px(10.)).p(px(12.)).rounded(px(8.)).bg(to_gpui_rgb(p.arena_well()))
                    .child(self.keycap("about-trace",self.tr(crate::msg::desk::SHOW_FRAME_TIMINGS),trace)
                        .on_click(cx.listener(move |v,_,_,cx|{
                            if v.drawer==Some(Drawer::About)&&v.lab.enabled&&v.lab_allowed()&&v.lab.trace==trace{
                                v.lab.trace=!trace;v.lab.count=0;v.lab.next=0;v.lab.previous=None;v.lab.diagnostic.clear();cx.notify();
                            }
                        })))
                    .child(self.body_text(self.tr(crate::msg::desk::SHOWS_P95_INTERVAL_LAST_32_UI)).whitespace_normal())
                    .child(self.keycap("about-detail",if detail {self.tr(crate::msg::desk::STOP_TEST)}else{self.tr(crate::msg::desk::EXPERIMENT_DETAIL_PREVIEW_30_S)},detail)
                        .on_click(cx.listener(move |v,_,_,cx|{
                            if v.drawer==Some(Drawer::About)&&v.lab.enabled&&v.lab_allowed()
                                &&v.lab.detail_until.is_some()==detail {
                                v.lab.detail_until=(!detail).then(||Instant::now()+Duration::from_secs(30));
                                v.gpu.set_monitor_quality(if detail {v.prefs.monitor_quality} else {2});
                                v.lab.trace=true;
                                cx.notify();
                            }
                        })))
                    .child(self.body_text(self.tr(crate::msg::desk::TEMPORARILY_OVERRIDES_PREVIEW_QUALITY_RESTORES_FOCUS)).whitespace_normal()));
        }
        let quit=cx.listener(|v:&mut VoidCastStudioView,_:&gpui::ClickEvent,w,cx| {
            if v.drawer==Some(Drawer::About) {v.show_drawer(None,w,cx);}
        });
        let card=v_flex().id("about-window").occlude().w(px((self.window_size.0-48.).clamp(280.,526.)))
            .max_h(px((self.window_size.1-50.).max(200.))).rounded(px(14.)).overflow_hidden()
            .border_1().border_color(to_gpui_rgb(p.border)).bg(to_gpui_rgb(p.arena_panel()))
            .on_mouse_down(gpui::MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_click(|_,_,cx|cx.stop_propagation())
            .child(h_flex().items_center().px(px(18.)).py(px(12.)).bg(to_gpui_rgb(p.arena_header())).flex_shrink_0()
                .child(self.heading(self.tr(crate::msg::desk::ABOUT_VOIDCAST)).flex_1())
                .child(self.keycap("close-about","×",false).w(px(30.)).on_click(quit)))
            .child(body);
        h_flex().id("about-modal").absolute().inset_0().occlude()
            .bg(to_gpui_hsla_alpha(Color::hex(0x040608),0.64)).items_center().justify_center()
            .on_click(cx.listener(|v,_,w,cx| if v.drawer==Some(Drawer::About) {v.show_drawer(None,w,cx);}))
            .child(card)
    }

    pub(super) fn diagnostics_overlay(&self) -> Option<Div> {
        if !self.lab.enabled || !self.lab.trace || self.lab.diagnostic.is_empty(){return None;}
        let p=self.theme.palette;
        let mut text=self.lab.diagnostic.clone();
        if let Some(t)=self.lab.detail_until {
            text.push_str(&format!("  ·  {}s", t.saturating_duration_since(Instant::now()).as_secs()+1));
        }
        Some(div().absolute().bottom(px(6.)).right(px(8.)).px(px(8.)).py(px(3.)).rounded(px(6.))
            .bg(to_gpui_rgb(p.arena_well())).text_color(to_gpui_rgb(p.arena_amber_text()))
            .text_size(crate::theme::compact_px(11.)).child(text))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn confirmation_has_a_time_and_project_boundary() {
        let t=Instant::now();
        assert!(!usable(t,t,3,3));
        assert!(usable(t,t+Duration::from_secs(1),3,3));
        assert!(!usable(t,t+Duration::from_secs(16),3,3));
        assert!(!usable(t,t+Duration::from_secs(1),3,5));
        assert!(!Lab::default().enabled);
    }
    #[test] fn missing_telemetry_never_fakes_zero(){
        assert_eq!(percent(None),"—");
        assert_eq!(percent(Some(0.)),"0%");
        assert_eq!(temperature(None),"—");
        assert_eq!(memory(Some((1,0)),true),"—");
        assert_eq!(memory(Some((4,8)),true),"50%");
    }
}
